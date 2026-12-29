//! One pass over the direct children of each folder. All rules share one record of results.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use flate2::Crc;
use serde::{Deserialize, Serialize};

use crate::convert::{self, Goal, Job};
use crate::error::{Error, Result, guarded};
use crate::kind::Kind;
use crate::place::Part;
use crate::traces::Trace;
use crate::{bytes, naming};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub memory: PathBuf,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// With one, the rule stays the same when anything else of it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub folder: PathBuf,
    pub kinds: Vec<String>,
    pub to: String,
    pub output: PathBuf,
    pub under: Option<String>,
    #[serde(default)]
    pub remove: Vec<String>,
    #[serde(default)]
    pub name: bool,
    #[serde(default = "on")]
    pub enabled: bool,
}

fn on() -> bool {
    true
}

fn invalid(message: impl Into<String>) -> Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into()).into()
}

fn kind(text: &str) -> Result<Kind> {
    Kind::ending(text).ok_or_else(|| invalid(format!("unknown ending {text:?}")))
}

impl Rule {
    fn identity(&self) -> Result<String> {
        self.id.clone().map_or_else(|| serde_json::to_string(self).map_err(|e| invalid(e.to_string())), Ok)
    }

    fn goal(&self) -> Result<Goal> {
        if self.kinds.is_empty() || self.folder.as_os_str().is_empty() || self.output.as_os_str().is_empty() {
            return Err(invalid("a rule needs a folder, at least one kind and an output folder"));
        }
        let limit = self.under.as_deref().map(|s| bytes::read(s).ok_or_else(|| invalid(format!("unknown size {s:?}"))));
        let trace = |s: &String| Trace::named(s).ok_or_else(|| invalid(format!("unknown trace {s:?}")));
        Ok(Goal {
            kind: Some(kind(&self.to)?),
            limit: limit.transpose()?,
            untold: self.remove.iter().map(trace).collect::<Result<_>>()?,
            ..Goal::default()
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Action {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub error: Option<String>,
}

impl Action {
    fn failed(input: PathBuf, error: impl ToString) -> Self {
        Self { input, output: None, error: Some(error.to_string()) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    size: u64,
    time: u64,
}

impl Stamp {
    fn told(info: &fs::Metadata) -> Self {
        Self { size: info.len(), time: info.last_write_time() }
    }

    fn of(file: &File) -> io::Result<Self> {
        Ok(Self::told(&file.metadata()?))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
enum Outcome {
    Made,
    Failed,
    /// It was there before the rule.
    Left,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    path: PathBuf,
    stamp: Stamp,
    outcome: Outcome,
}

/// What became of the files of one rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub made: usize,
    pub failed: Vec<PathBuf>,
    /// How many are still there that came before the rule.
    pub left: usize,
}

/// The kinds of files that were looked into, so that the next pass need not open them again.
#[derive(Default)]
pub struct Kinds(HashMap<PathBuf, (Stamp, Option<Kind>)>);

impl Kinds {
    fn known(&self, path: &Path, stamp: Stamp) -> Option<Option<Kind>> {
        self.0.get(path).filter(|(then, _)| *then == stamp).map(|(_, kind)| *kind)
    }

    fn of(&mut self, path: &Path, stamp: Stamp) -> Result<Option<Kind>> {
        if let Some(kind) = self.known(path, stamp) {
            return Ok(kind);
        }
        let kind = guarded(|| Ok(Kind::of(path)?))?;
        self.0.insert(path.to_owned(), (stamp, kind));
        Ok(kind)
    }
}

/// How far the file is that a rule is at. It breaks off to end the pass; the file is then still to be done.
pub type Step<'a> = &'a (dyn Fn(&str, f32) -> ControlFlow<()> + Sync);

#[derive(Default)]
pub struct Pass {
    pub actions: Vec<Action>,
    /// Another program still writes to a file, so the next pass is due soon.
    pub waits: bool,
    pub is_stopped: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Memory {
    done: BTreeMap<String, BTreeMap<PathBuf, Seen>>,
    results: BTreeSet<PathBuf>,
    publishing: Option<Publishing>,
}

/// What was about to get its name when the last pass ended.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Publishing {
    rule: String,
    input: PathBuf,
    output: PathBuf,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record<T> {
    checksum: u32,
    memory: T,
}

fn key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

impl Memory {
    fn checksum(&self) -> Result<u32> {
        let mut sum = Crc::new();
        sum.update(&serde_json::to_vec(self).map_err(|e| invalid(e.to_string()))?);
        Ok(sum.sum())
    }

    fn read(path: &Path) -> Result<Self> {
        let data = match fs::read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let Record { checksum, mut memory }: Record<Self> =
            serde_json::from_slice(&data).map_err(|e| invalid(format!("cannot read memory {}: {e}", path.display())))?;
        if memory.checksum()? != checksum {
            return Err(invalid(format!("damaged memory {}", path.display())));
        }
        if let Some(Publishing { rule, input, output }) = memory.publishing.take()
            && !output.try_exists()?
        {
            // The computer went off before the result had its name, so that input is still to be done.
            memory.results.remove(&key(&output));
            memory.done.get_mut(&rule).and_then(|files| files.remove(&key(&input)));
        }
        Ok(memory)
    }

    fn save(&self, path: &Path) -> Result<()> {
        let record = Record { checksum: self.checksum()?, memory: self };
        let part = Part::of(path)?;
        let mut file = File::create(&part.0)?;
        file.write_all(&serde_json::to_vec(&record).map_err(|e| invalid(e.to_string()))?)?;
        file.sync_all()?;
        drop(file);
        part.finish(path, true)
    }

    fn made(&self, path: &Path) -> bool {
        key(path).ancestors().any(|parent| self.results.contains(parent))
    }

    fn known(&self, rule: &str, path: &Path, stamp: Stamp) -> bool {
        self.seen(rule, path, stamp).is_some()
    }

    fn seen(&self, rule: &str, path: &Path, stamp: Stamp) -> Option<Outcome> {
        let seen = self.done.get(rule)?.get(&key(path))?;
        (seen.stamp == stamp).then_some(seen.outcome)
    }

    fn see(&mut self, rule: &str, path: &Path, stamp: Stamp, outcome: Outcome) {
        let seen = Seen { path: path.to_owned(), stamp, outcome };
        self.done.entry(rule.to_owned()).or_default().insert(key(path), seen);
    }
}

struct Work<'a> {
    rule: &'a Rule,
    identity: String,
    kinds: Vec<Kind>,
    goal: Goal,
    output: PathBuf,
    /// Those that were there before the rule are to be done as well.
    takes_all: bool,
    files: Vec<(PathBuf, Stamp)>,
}

/// A browser gives a download its name when it is complete.
const UNFINISHED: [&str; 6] = ["part", "crdownload", "download", "partial", "opdownload", "tmp"];
/// Windows fetches such a file from the cloud when it is read.
const AWAY: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;

/// What the folder tells of its files, without opening one.
fn snapshot(folder: &Path, excluded: &[PathBuf], memory: &Memory) -> Result<Vec<(PathBuf, Stamp)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(fs::canonicalize(folder)?)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if !entry.file_type().is_ok_and(|t| t.is_file())
            || name.starts_with("~$")
            || name.rsplit_once('.').is_some_and(|(_, ending)| UNFINISHED.contains(&ending))
            || excluded.contains(&key(&path))
            || memory.made(&path)
        {
            continue;
        }
        if let Ok(info) = entry.metadata()
            && info.file_attributes() & AWAY == 0
        {
            files.push((path, Stamp::told(&info)));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Hold a read share through publication, so a writer cannot start between the second look and the rename.
fn stable(path: &Path, before: Stamp) -> Option<File> {
    const SHARE_READ: u32 = 1;
    let file = OpenOptions::new().read(true).share_mode(SHARE_READ).open(path).ok()?;
    (Stamp::of(&file).ok()? == before).then_some(file)
}

impl Work<'_> {
    /// A file that has the ending already stays as it is, unless more than its ending is to change.
    fn wants(&self, kind: Kind) -> bool {
        self.kinds.contains(&kind) && (Some(kind) != self.goal.kind || self.goal.limit.is_some() || !self.goal.untold.is_empty())
    }

    fn is_done(&self, memory: &Memory, file: &Path, stamp: Stamp) -> bool {
        memory.seen(&self.identity, file, stamp).is_some_and(|outcome| outcome != Outcome::Left || !self.takes_all)
    }

    fn convert(&self, input: &Path, memory: &mut Memory, path: &Path, step: Step) -> Result<PathBuf> {
        let proposed = if self.rule.name { naming::base(input).ok().flatten() } else { None };
        let base = proposed.unwrap_or_else(|| convert::stem(input));
        fs::create_dir_all(&self.output)?;
        let folder = fs::canonicalize(&self.output)?;
        let ending = self.goal.kind.ok_or(Error::Unknown)?.endings()[0];
        for number in 1..=u32::MAX {
            let name = naming::filename(&base, ending, number);
            if folder.join(&name).try_exists()? {
                continue;
            }
            let stem = &name[..name.len() - ending.len() - 1];
            let job = Job { input: input.to_owned(), name: stem.to_owned() };
            // A result may be a folder or have a track mark. Only the converter knows its final path.
            let mut added = None;
            let notice = |output: &Path| {
                if key(output) == key(path) {
                    return Err(Error::OutputExists(output.display().to_string()));
                }
                let (rule, input) = (self.identity.clone(), input.to_owned());
                memory.publishing = Some(Publishing { rule, input, output: output.to_owned() });
                let output = key(output);
                if memory.results.insert(output.clone()) {
                    added = Some(output);
                }
                memory.save(path)
            };
            let progress = &|done: f32| step(&self.identity, done);
            let result = convert::with_notice(&job, &folder, false, &self.goal, progress, notice);
            memory.publishing = None;
            if result.is_err()
                && let Some(output) = added
            {
                memory.results.remove(&output);
            }
            match result {
                Err(Error::OutputExists(_)) => continue,
                other => return other.map(|report| report.output),
            }
        }
        Err(Error::OutputExists(base))
    }
}

/// Relative paths in the rules are beside the JSON file.
pub fn tend(file: &Path) -> Result<Vec<Action>> {
    let file = fs::canonicalize(file)?;
    let rules: Rules = serde_json::from_slice(&fs::read(&file)?).map_err(|e| invalid(format!("{}: {e}", file.display())))?;
    let parent = file.parent().ok_or_else(|| invalid("the rules need a file name"))?;
    let go_on: Step = &|_, _| ControlFlow::Continue(());
    Ok(run(&rules, parent, Some(&file), &mut Kinds::default(), None, go_on)?.actions)
}

/// `whole` is the rule for which also those files are converted that were there before it.
pub fn apply(rules: &Rules, parent: &Path, kinds: &mut Kinds, whole: Option<&str>, step: Step) -> Result<Pass> {
    run(rules, parent, None, kinds, whole, step)
}

/// Where the memory lies, and the file that is there while one pass writes to it.
fn places(rules: &Rules, parent: &Path) -> Result<(PathBuf, PathBuf)> {
    let path = parent.join(&rules.memory);
    let name = rules.memory.file_name().ok_or_else(|| invalid("memory needs a file name"))?;
    let folder = path.parent().ok_or_else(|| invalid("memory needs a folder"))?;
    fs::create_dir_all(folder)?;
    let path = fs::canonicalize(folder)?.join(name);
    let lock = path.with_added_extension("lock");
    Ok((path, lock))
}

/// The file of a pass that has just ended can still be there for a moment.
fn hold(lock: &Path) -> Result<File> {
    const DELETE_ON_CLOSE: u32 = 0x04000000;
    const PATIENCE: Duration = Duration::from_secs(2);
    let begun = Instant::now();
    loop {
        match OpenOptions::new().write(true).create_new(true).custom_flags(DELETE_ON_CLOSE).open(lock) {
            Err(error)
                if matches!(error.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied)
                    && begun.elapsed() < PATIENCE =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            done => return Ok(done?),
        }
    }
}

/// Leaves alone what is in the folders of the rules `ids` now, and forgets the rules that are gone.
pub fn leave(rules: &Rules, parent: &Path, kinds: &mut Kinds, ids: &[String]) -> Result<()> {
    let (path, lock) = places(rules, parent)?;
    let _held = hold(&lock)?;
    let mut memory = Memory::read(&path)?;
    let all = rules.rules.iter().map(Rule::identity).collect::<Result<BTreeSet<_>>>()?;
    memory.done.retain(|rule, _| all.contains(rule));
    for item in works(rules, parent, None)?.iter().filter(|item| ids.contains(&item.identity)) {
        if let Some(files) = memory.done.get_mut(&item.identity) {
            files.retain(|_, seen| seen.outcome != Outcome::Left);
        }
        // A folder that is not there has nothing to leave.
        let files = snapshot(&parent.join(&item.rule.folder), &[key(&path), key(&lock)], &memory).unwrap_or_default();
        for (file, stamp) in files {
            let kind = kinds.of(&file, stamp).ok().flatten().or_else(|| Kind::named(&file));
            if !memory.known(&item.identity, &file, stamp) && kind.is_some_and(|kind| item.wants(kind)) {
                memory.see(&item.identity, &file, stamp, Outcome::Left);
            }
        }
    }
    memory.save(&path)
}

pub fn states(rules: &Rules, parent: &Path) -> Result<BTreeMap<String, State>> {
    let memory = Memory::read(&places(rules, parent)?.0)?;
    let state = |files: &BTreeMap<PathBuf, Seen>| {
        let of = |outcome| files.values().filter(move |seen| seen.outcome == outcome);
        State {
            made: of(Outcome::Made).count(),
            failed: of(Outcome::Failed).map(|seen| seen.path.clone()).filter(|path| path.exists()).collect(),
            left: of(Outcome::Left).filter(|seen| seen.path.exists()).count(),
        }
    };
    Ok(memory.done.iter().map(|(rule, files)| (rule.clone(), state(files))).collect())
}

fn works<'a>(rules: &'a Rules, parent: &Path, whole: Option<&str>) -> Result<Vec<Work<'a>>> {
    let mut work = Vec::new();
    for rule in &rules.rules {
        let goal = rule.goal()?;
        let kinds = rule.kinds.iter().map(|s| kind(s)).collect::<Result<_>>()?;
        if rule.enabled {
            let identity = rule.identity()?;
            work.push(Work {
                rule,
                takes_all: whole == Some(identity.as_str()),
                identity,
                kinds,
                goal,
                output: parent.join(&rule.output),
                files: Vec::new(),
            });
        }
    }
    Ok(work)
}

fn run(rules: &Rules, parent: &Path, config: Option<&Path>, kinds: &mut Kinds, whole: Option<&str>, step: Step) -> Result<Pass> {
    let mut work = works(rules, parent, whole)?;
    let (path, lock) = places(rules, parent)?;
    let mut excluded = vec![key(&path), key(&lock)];
    if let Some(file) = config {
        if excluded.contains(&key(file)) {
            return Err(invalid("the rules and their memory need different names"));
        }
        excluded.push(key(file));
    }
    let mut held = None;
    let mut memory = Memory::read(&path)?;
    let mut pass = Pass::default();
    // No file made during this pass can enter these finite lists. Future passes exclude every result and its children.
    let outputs: BTreeSet<_> = work.iter().map(|item| key(&item.output)).collect();
    let mut folders = BTreeMap::new();
    for item in &mut work {
        let folder = parent.join(&item.rule.folder);
        let files = folders.entry(key(&folder)).or_insert_with(|| match snapshot(&folder, &excluded, &memory) {
            Ok(files) => files,
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound && outputs.contains(&key(&folder)) => Vec::new(),
            Err(error) => {
                pass.actions.push(Action::failed(folder, error));
                Vec::new()
            }
        });
        let is_other =
            |file: &Path, stamp| kinds.known(file, stamp).is_some_and(|kind| !kind.is_some_and(|kind| item.wants(kind)));
        let mut due = Vec::new();
        for (file, stamp) in files.iter().filter(|(file, stamp)| !item.is_done(&memory, file, *stamp) && !is_other(file, *stamp))
        {
            // The folder may tell an older size than the file itself.
            match File::open(file).and_then(|open| Stamp::of(&open)) {
                Ok(now) if now != *stamp && (item.is_done(&memory, file, now) || is_other(file, now)) => {}
                Ok(now) => due.push((file.clone(), now)),
                Err(error) => pass.waits |= error.kind() != io::ErrorKind::NotFound,
            }
        }
        item.files = due;
    }
    if work.iter().any(|item| !item.files.is_empty()) {
        thread::sleep(Duration::from_millis(250));
    }
    for item in work {
        for (input, stamp) in &item.files {
            if item.is_done(&memory, input, *stamp) || memory.made(input) {
                continue;
            }
            if step(&item.identity, 0.0).is_break() {
                pass.is_stopped = true;
                return Ok(pass);
            }
            let Some(_hold) = stable(input, *stamp) else {
                pass.waits = true;
                continue;
            };
            let found = kinds.of(input, *stamp);
            let kind = found.as_ref().ok().copied().flatten().or_else(|| Kind::named(input));
            if !kind.is_some_and(|kind| item.wants(kind)) {
                continue;
            }
            // Taking a lock on an idle pass would itself wake a watcher of this folder.
            if held.is_none() {
                held = Some(hold(&lock)?);
                memory = Memory::read(&path)?;
                if item.is_done(&memory, input, *stamp) || memory.made(input) {
                    continue;
                }
            }
            let before = memory.done.get(&item.identity).and_then(|files| files.get(&key(input))).cloned();
            memory.see(&item.identity, input, *stamp, Outcome::Made);
            let result = found.and_then(|_| item.convert(input, &mut memory, &path, step));
            match (&result, before) {
                (Ok(_), _) => {}
                (Err(Error::Stopped), Some(before)) => {
                    drop(memory.done.entry(item.identity.clone()).or_default().insert(key(input), before))
                }
                (Err(Error::Stopped), None) => drop(memory.done.entry(item.identity.clone()).or_default().remove(&key(input))),
                (Err(_), _) => memory.see(&item.identity, input, *stamp, Outcome::Failed),
            }
            memory.save(&path)?;
            if matches!(result, Err(Error::Stopped)) {
                pass.is_stopped = true;
                return Ok(pass);
            }
            let action = match result {
                Ok(output) => Action { input: input.clone(), output: Some(output), error: None },
                Err(error) => Action::failed(input.clone(), error),
            };
            pass.actions.push(action);
        }
    }
    Ok(pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_either_size_or_time_matters() {
        let mut memory = Memory::default();
        let path = Path::new("note.md");
        let stamp = Stamp { size: 1, time: 2 };
        memory.see("rule", path, stamp, Outcome::Made);
        assert!(memory.known("rule", path, stamp));
        assert!(!memory.known("rule", path, Stamp { size: 2, ..stamp }));
        assert!(!memory.known("rule", path, Stamp { time: 3, ..stamp }));
        assert!(!memory.known("other", path, stamp));
    }

    #[test]
    fn even_a_page_inside_a_result_is_left_alone() {
        let mut memory = Memory::default();
        memory.results.insert(key(Path::new("Book")));
        assert!(memory.made(Path::new("book/page.png")));
        assert!(!memory.made(Path::new("books/page.png")));
    }

    #[test]
    fn a_pass_that_was_cut_off_is_made_up_for() {
        let folder = tempfile();
        let (path, input, output) = (folder.join("memory.json"), folder.join("a.png"), folder.join("a.jpg"));
        let mut memory = Memory::default();
        let stamp = Stamp { size: 1, time: 2 };
        memory.see("rule", &input, stamp, Outcome::Made);
        memory.results.insert(key(&output));
        memory.publishing = Some(Publishing { rule: "rule".into(), input: input.clone(), output: output.clone() });
        memory.save(&path).unwrap();
        let read = Memory::read(&path).unwrap();
        assert!(!read.known("rule", &input, stamp) && !read.made(&output));
        fs::write(&output, "made").unwrap();
        let read = Memory::read(&path).unwrap();
        assert!(read.known("rule", &input, stamp) && read.made(&output));
        fs::remove_dir_all(folder).unwrap();
    }

    fn tempfile() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("converthing-rules-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn what_was_there_before_the_rule_is_left_until_somebody_asks_for_it() {
        let folder = tempfile().with_extension("left");
        let inbox = folder.join("inbox");
        fs::create_dir_all(&inbox).unwrap();
        let put = |name: &str| fs::write(inbox.join(name), format!("# {name}\n\nA letter.\n")).unwrap();
        ["old.md", "older.md", "note.txt.crdownload"].into_iter().for_each(put);
        let rule = Rule {
            id: Some("1".into()),
            folder: inbox.clone(),
            kinds: vec!["md".into(), "html".into()],
            to: "html".into(),
            output: inbox.clone(),
            under: None,
            remove: Vec::new(),
            name: false,
            enabled: true,
        };
        let rules = Rules { memory: "memory.json".into(), rules: vec![rule] };
        let mut kinds = Kinds::default();
        let go: Step = &|_, _| ControlFlow::Continue(());
        let state = || states(&rules, &folder).unwrap().remove("1").unwrap_or_default();
        leave(&rules, &folder, &mut kinds, &["1".into()]).unwrap();
        assert_eq!(state(), State { made: 0, failed: Vec::new(), left: 2 });
        put("new.md");
        let pass = apply(&rules, &folder, &mut kinds, None, go).unwrap();
        assert_eq!((pass.actions.len(), pass.waits, state()), (1, false, State { made: 1, failed: Vec::new(), left: 2 }));
        assert!(inbox.join("new.html").exists() && !inbox.join("old.html").exists());
        let stop: Step = &|_, _| ControlFlow::Break(());
        assert!(apply(&rules, &folder, &mut kinds, Some("1"), stop).unwrap().is_stopped);
        assert_eq!(state().left, 2);
        assert_eq!(apply(&rules, &folder, &mut kinds, Some("1"), go).unwrap().actions.len(), 2);
        assert_eq!(state(), State { made: 3, failed: Vec::new(), left: 0 });
        assert!(apply(&rules, &folder, &mut kinds, Some("1"), go).unwrap().actions.is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_broken_record_is_not_an_empty_one() {
        assert!(serde_json::from_str::<Memory>("{}").is_err());
        assert!(serde_json::from_str::<Rules>(r#"{"memory":"m","rules":[],"extra":true}"#).is_err());
    }
}
