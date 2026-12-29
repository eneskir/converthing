//! Files of Word, Excel, PowerPoint and OpenDocument: archives of parts that are tied to each other. A part that goes takes along
//! what only it was tied to.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{Seek, Write};

use crate::error::Result;
use crate::kind::Kind;
use crate::parts::{Parts, Tie};
use crate::xml::{self, Element};
use crate::zip;

use super::cutting::{Act, Seen, applied, cut, find};
use super::{Sweep, Trace, picture, playing};

/// How deep documents in documents are followed.
const DEEPEST: usize = 3;
/// What Word itself writes where it takes a name away.
const NOBODY: &str = "Author";
const NOT_SIGNED: &str = "It is not signed any more: a signature holds only for the file as it was";
const NO_RULE: &str = "Rules for cells that looked something up on a hidden sheet are gone";
const NO_FORMULA: &str = "Cells that were worked out from a hidden sheet keep their value without the formula";

pub(super) fn can(kind: Kind) -> bool {
    matches!(kind, Kind::Docx | Kind::Xlsx | Kind::Pptx | Kind::Odt | Kind::Ods | Kind::Odp)
}

/// Notes what the document tells and writes it without what goes. Says what else is lost by it.
/// Without `out` it only looks.
pub(super) fn swept<W: Write + Seek>(data: Vec<u8>, out: Option<W>, sweep: &mut Sweep) -> Result<Vec<String>> {
    within(data, out, sweep, 0)
}

fn within<W: Write + Seek>(data: Vec<u8>, out: Option<W>, sweep: &mut Sweep, depth: usize) -> Result<Vec<String>> {
    let parts = Parts::open(data)?;
    let is_open_document = parts.has("content.xml") && parts.has("META-INF/manifest.xml");
    let plan = if is_open_document { Plan::of_open_document(&parts, sweep) } else { Plan::of(&parts, sweep)? };
    let mut out = out.map(zip::Writer::new);
    let names: Vec<_> = parts.names().map(str::to_owned).collect();
    let mut seen = HashSet::new();
    let mut losses = Vec::new();
    for name in names {
        // One name twice would be read as the last one.
        if name.ends_with('/') || plan.gone.contains(&key(&name)) || !seen.insert(key(&name)) {
            continue;
        }
        let before = parts.bytes(&name)?;
        let after = plan.part(&name, &before, is_open_document, sweep, &mut losses, depth)?;
        let Some(out) = &mut out else { continue };
        if name == "mimetype" {
            out.store(&name, &after)?;
        } else {
            out.pack_all(&name, &after)?;
        }
    }
    out.map(zip::Writer::finish).transpose()?;
    if plan.was_signed && !sweep.unwanted.is_empty() {
        losses.push(NOT_SIGNED.to_owned());
    }
    losses.sort_unstable();
    losses.dedup();
    Ok(losses)
}

/// Turns the changes that Word follows around: what was added counts as deleted, what was deleted as added, and what looks new has
/// its old look. Accepting them all then brings the text back as it was before them.
pub(super) fn turned_around<W: Write + Seek>(data: Vec<u8>, out: W) -> Result<()> {
    let parts = Parts::open(data)?;
    let mut out = zip::Writer::new(out);
    for name in parts.names().filter(|name| !name.ends_with('/')) {
        let known = key(name);
        if known.starts_with("word/") && known.ends_with(".xml") && has_changes(&parts, name) {
            let text = parts.text(name)?;
            out.pack_all(name, in_utf8(&turned(&text)?).as_bytes())?;
        } else {
            out.pack_all(name, &parts.bytes(name)?)?;
        }
    }
    out.finish().map(drop)
}

/// Programs do not agree on capitals.
fn key(name: &str) -> String {
    name.trim_start_matches('/').to_lowercase()
}

/// What goes as a whole.
#[derive(Default)]
struct Plan {
    /// The names of parts.
    gone: HashSet<String>,
    /// Which ties of a part are cut, by their names.
    cut: HashMap<String, HashSet<String>>,
    /// Hidden sheets that go, by their titles, and all by their order.
    sheets: Vec<(String, bool)>,
    /// The words that the other sheets use, by their number in the list of all words.
    words: HashSet<usize>,
    /// A slide or a sheet goes.
    hides: bool,
    /// The looks of an OpenDocument that hide what has them: the family and the name.
    hiding: HashSet<(String, String)>,
    was_signed: bool,
}

impl Plan {
    fn of(parts: &Parts, sweep: &mut Sweep) -> Result<Self> {
        let mut plan = Self::default();
        let mut ties: HashMap<String, Vec<Tie>> = HashMap::new();
        let mut waiting = vec![String::new()];
        while let Some(part) = waiting.pop() {
            if ties.contains_key(&key(&part)) {
                continue;
            }
            let own = parts.ties(&part)?;
            waiting.extend(own.iter().filter(|tie| !tie.is_outside && parts.has(&tie.target)).map(|tie| tie.target.clone()));
            ties.insert(key(&part), own);
        }
        let mut owners: Vec<_> = ties.keys().cloned().collect();
        owners.sort_unstable();
        let has_changes = ties.values().flatten().any(|tie| tie.kind == "officeDocument" && has_changes(parts, &tie.target));
        let keeps_people = has_changes && !sweep.unwanted.contains(&Trace::Changes);
        for owner in &owners {
            for tie in &ties[owner] {
                let words = || parts.text(&tie.target).map(|text| words_of(&text)).unwrap_or_default();
                let goes = match tie.kind.as_str() {
                    "attachedTemplate" => tie.is_outside && sweep.meets(Trace::Folders, &tie.target),
                    _ if tie.is_outside || !parts.has(&tie.target) => false,
                    "thumbnail" => sweep.meets(Trace::Preview, ""),
                    "comments" | "threadedComment" => holds_notes(parts, &tie.target) && sweep.meets(Trace::Comments, &words()),
                    "commentsExtended" | "commentsIds" | "commentsExtensible" => sweep.unwanted.contains(&Trace::Comments),
                    "people" | "person" | "commentAuthors" | "authors" => {
                        sweep.unwanted.contains(&Trace::Comments) && !keeps_people
                    }
                    "notesSlide" => {
                        let said = notes(parts, &tie.target);
                        !said.is_empty() && sweep.meets(Trace::Notes, &said)
                    }
                    // What other programs noted of the document, such as who it is filed under.
                    "customXml" => {
                        let said = words();
                        !said.trim().is_empty() && sweep.meets(Trace::Other, &said)
                    }
                    "printerSettings" => sweep.meets(Trace::Other, "printer settings"),
                    "origin" => {
                        plan.was_signed = true;
                        sweep.meets(Trace::Signature, "");
                        !sweep.unwanted.is_empty()
                    }
                    "slide" => {
                        let is_hidden =
                            parts.element(&tie.target).is_ok_and(|slide| matches!(slide.get("show"), Some("0" | "false")));
                        let goes = is_hidden && sweep.meets(Trace::Hidden, &words());
                        plan.hides |= goes;
                        goes
                    }
                    _ => false,
                };
                if goes {
                    plan.cut.entry(owner.clone()).or_default().insert(tie.id.clone());
                }
            }
        }
        plan.hidden_sheets(parts, &ties, sweep)?;

        let reached = |cut: &HashMap<String, HashSet<String>>| {
            let mut reached = HashSet::new();
            let mut waiting = vec![String::new()];
            while let Some(part) = waiting.pop() {
                let own = ties.get(&part).map(Vec::as_slice).unwrap_or_default();
                let is_cut = |tie: &Tie| cut.get(&part).is_some_and(|cut| cut.contains(&tie.id));
                let next: Vec<_> = own.iter().filter(|tie| !tie.is_outside && !is_cut(tie)).map(|tie| key(&tie.target)).collect();
                if reached.insert(part) {
                    waiting.extend(next);
                }
            }
            reached
        };
        let after = reached(&plan.cut);
        for part in reached(&HashMap::new()).difference(&after) {
            let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
            plan.gone.insert(key(&format!("{folder}/_rels/{file}.rels")));
            plan.gone.insert(part.clone());
        }
        Ok(plan)
    }

    /// A sheet that nobody sees without looking for it.
    fn hidden_sheets(&mut self, parts: &Parts, ties: &HashMap<String, Vec<Tie>>, sweep: &mut Sweep) -> Result<()> {
        let Some(book) = ties[""].iter().find(|tie| tie.kind == "officeDocument") else { return Ok(()) };
        let owner = key(&book.target);
        if !owner.ends_with("workbook.xml") {
            return Ok(());
        }
        let book = parts.element(&book.target)?;
        for sheet in book.child("sheets").into_iter().flat_map(Element::children) {
            let title = sheet.get("name").unwrap_or_default();
            let goes = matches!(sheet.get("state"), Some("hidden" | "veryHidden")) && sweep.meets(Trace::Hidden, title);
            self.sheets.push((title.to_owned(), goes));
            if goes && let Some(id) = sheet.get("id") {
                self.cut.entry(owner.clone()).or_default().insert(id.to_owned());
            }
        }
        if self.sheets.iter().any(|(_, goes)| *goes) {
            self.hides = true;
            let cut = &self.cut[&owner];
            for tie in ties[&owner].iter().filter(|tie| tie.kind == "worksheet" && !cut.contains(&tie.id)) {
                cut_words(&parts.text(&tie.target)?, &mut self.words)?;
            }
            // The order of working out names every sheet, and Excel makes a new one by itself.
            let chain = ties[&owner].iter().filter(|tie| tie.kind == "calcChain").map(|tie| tie.id.clone());
            self.cut.entry(owner.clone()).or_default().extend(chain.collect::<Vec<_>>());
        }
        Ok(())
    }

    fn of_open_document(parts: &Parts, sweep: &mut Sweep) -> Self {
        let mut plan = Self::default();
        for name in parts.names() {
            let known = key(name);
            let goes = if known.starts_with("thumbnails/") && !known.ends_with('/') {
                sweep.meets(Trace::Preview, "")
            } else if known.starts_with("meta-inf/") && known.contains("signatures") {
                plan.was_signed = true;
                sweep.meets(Trace::Signature, "");
                !sweep.unwanted.is_empty()
            } else if known.starts_with("versions/") || known == "versionlist.xml" {
                sweep.meets(Trace::Versions, "")
            } else {
                false
            };
            if goes {
                plan.gone.insert(known);
            }
        }
        for part in ["styles.xml", "content.xml"] {
            let Ok(root) = parts.element(part) else { continue };
            for style in root.children().filter(|child| child.name.ends_with("styles")).flat_map(Element::children) {
                let hides = style.children().any(|look| {
                    matches!(
                        (xml::local(&look.name), look.get("display"), look.get("visibility")),
                        ("table-properties", Some("false"), _) | ("text-properties", Some("none"), _) | (_, _, Some("hidden"))
                    )
                });
                if hides && let (Some(family), Some(name)) = (style.get("family"), style.get("name")) {
                    plan.hiding.insert((family.to_owned(), name.to_owned()));
                }
            }
            let sheets = root.child("body").and_then(|body| body.child("spreadsheet"));
            for sheet in sheets.into_iter().flat_map(Element::children).filter(|child| child.name == "table:table") {
                let title = sheet.get("name").unwrap_or_default();
                let is_hidden = plan.hides_it("table", sheet.get("style-name"));
                plan.sheets.push((title.to_owned(), is_hidden && sweep.meets(Trace::Hidden, title)));
            }
        }
        plan
    }

    fn names_gone(&self, address: &str) -> bool {
        self.sheets.iter().any(|(title, goes)| *goes && names_open_sheet(address, title))
    }

    fn hides_it(&self, family: &str, look: Option<&str>) -> bool {
        look.is_some_and(|look| self.hiding.contains(&(family.to_owned(), look.to_owned())))
    }

    fn part(
        &self,
        name: &str,
        before: &[u8],
        is_open_document: bool,
        sweep: &mut Sweep,
        losses: &mut Vec<String>,
        depth: usize,
    ) -> Result<Vec<u8>> {
        let known = key(name);
        let ending = known.rsplit_once('.').map_or("", |(_, ending)| ending);
        if !matches!(ending, "xml" | "rels" | "vml") {
            return Ok(inner(before, ending, sweep, losses, depth));
        }
        let text = xml::text_of(before);
        let new = if is_open_document {
            self.open_document(&known, &text, sweep, losses)
        } else {
            self.tied(&known, &text, sweep, losses)
        };
        let new = match new {
            Ok(new) => new,
            Err(_) => {
                sweep.is_stuck |= !sweep.unwanted.is_empty();
                return Ok(before.to_vec());
            }
        };
        Ok(if new == text { before.to_vec() } else { in_utf8(&new).into_owned().into_bytes() })
    }

    fn tied<'a>(&self, name: &str, text: &'a str, sweep: &mut Sweep, losses: &mut Vec<String>) -> Result<Cow<'a, str>> {
        if name == "[content_types].xml" {
            return cut(text, |seen| {
                let part = if seen.own() == "Override" { seen.tag.get("PartName") } else { None };
                if part.is_some_and(|part| self.gone.contains(&key(&part))) { Act::Drop } else { Act::Stay }
            });
        }
        if let Some(owner) = name.strip_suffix(".rels") {
            let (folder, file) = owner.rsplit_once("_rels/").unwrap_or(("", owner));
            let Some(ids) = self.cut.get(&format!("{folder}{file}")) else { return Ok(text.into()) };
            return cut(text, |seen| {
                let is_cut = seen.own() == "Relationship" && seen.tag.get("Id").is_some_and(|id| ids.contains(&*id));
                if is_cut { Act::Drop } else { Act::Stay }
            });
        }
        let text = match self.cut.get(name) {
            Some(ids) => Cow::Owned(self.untied(text, ids)?.into_owned()),
            None => Cow::Borrowed(text),
        };
        let file = name.rsplit('/').next().unwrap_or(name);
        let new = match name.split('/').next().unwrap_or_default() {
            "docprops" if file == "core.xml" => about(&text, sweep),
            "docprops" if file == "app.xml" => about_the_program(&text, self.hides, sweep),
            "docprops" if file == "custom.xml" => cut(&text, |seen| {
                let goes = seen.own() == "property" && {
                    let name = seen.tag.get("name").unwrap_or_default();
                    sweep.meets(Trace::Other, &format!("{name}: {}", seen.said()))
                };
                if goes { Act::Drop } else { Act::Stay }
            }),
            "word" => written(&text, sweep),
            "xl" => self.table(file, &text, sweep, losses),
            "ppt" => cut(&text, |seen| people(seen, sweep)),
            _ => return Ok(Cow::Owned(text.into_owned())),
        }?;
        Ok(Cow::Owned(new.into_owned()))
    }

    /// What names a tie that is cut goes with it.
    fn untied<'a>(&self, text: &'a str, ids: &HashSet<String>) -> Result<Cow<'a, str>> {
        let is_cut = |name: &str, value: &str| name.contains(':') && xml::local(name) == "id" && ids.contains(value);
        let mut numbers = HashSet::new();
        let new = cut(text, |seen| {
            if !seen.tag.attributes().any(|(name, value)| is_cut(name, &value)) {
                return Act::Stay;
            }
            if seen.own() == "pageSetup" {
                return seen.change(|name, value| is_cut(name, value).then_some(None));
            }
            if seen.own() == "sldId" {
                let own = seen.tag.attributes().find(|(name, _)| *name == "id");
                numbers.extend(own.map(|(_, id)| id.into_owned()));
            }
            Act::Drop
        })?;
        if numbers.is_empty() {
            return Ok(new);
        }
        // The sections of a presentation list its slides once more.
        let new = cut(&new, |seen| {
            let is_listed = seen.tag.local() == "sldId"
                && seen.own().is_empty()
                && seen.tag.get("id").is_some_and(|id| numbers.contains(&*id));
            if is_listed { Act::Drop } else { Act::Stay }
        })?;
        Ok(Cow::Owned(new.into_owned()))
    }

    fn table<'a>(&self, file: &str, text: &'a str, sweep: &mut Sweep, losses: &mut Vec<String>) -> Result<Cow<'a, str>> {
        let gone: Vec<_> = self.sheets.iter().filter(|(_, goes)| *goes).map(|(title, _)| title.as_str()).collect();
        let names_gone = |formula: &str| gone.iter().any(|title| names_sheet(formula, title));
        if !gone.is_empty() && text.contains("chartSpace") {
            return charted(text, &names_gone, sweep, losses);
        }
        let mut word = 0;
        let new = cut(text, |seen| match seen.own() {
            // What only a hidden sheet said stands here as well.
            "si" if file == "sharedstrings.xml" && !gone.is_empty() => {
                word += 1;
                if self.words.contains(&(word - 1)) { Act::Stay } else { Act::Becomes("<si><t></t></si>".to_owned()) }
            }
            // The numbers of a table that sums up a sheet lie beside it.
            "worksheetSource" if seen.tag.get("sheet").is_some_and(|sheet| gone.contains(&&*sheet)) => {
                sweep.is_stuck = true;
                Act::Stay
            }
            _ if !gone.is_empty()
                && matches!(seen.tag.local(), "conditionalFormatting" | "conditionalFormattings" | "dataValidations")
                && seen.parts().iter().all(|part| names_gone(part)) =>
            {
                losses.push(NO_RULE.to_owned());
                Act::Drop
            }
            _ if !gone.is_empty() && matches!(seen.tag.local(), "cfRule" | "dataValidation") && names_gone(&seen.said()) => {
                losses.push(NO_RULE.to_owned());
                Act::Drop
            }
            "dataValidations" if !gone.is_empty() => seen.change(|name, _| (name == "count").then_some(None)),
            "definedName" if names_gone(&seen.said()) => Act::Drop,
            "definedName" if !gone.is_empty() => {
                let place = seen.tag.get("localSheetId").and_then(|place| place.parse::<usize>().ok());
                let Some(place) = place.filter(|place| *place < self.sheets.len()) else { return Act::Stay };
                if self.sheets[place].1 {
                    return Act::Drop;
                }
                let place = self.sheets[..place].iter().filter(|(_, goes)| !goes).count();
                seen.change(|name, _| (name == "localSheetId").then(|| Some(place.to_string())))
            }
            "workbookView" if !gone.is_empty() => {
                seen.change(|name, _| matches!(name, "activeTab" | "firstSheet").then_some(None))
            }
            "f" if !gone.is_empty() && names_gone(&seen.said()) => {
                losses.push(NO_FORMULA.to_owned());
                Act::Drop
            }
            "fileSharing" => seen.change(|name, value| {
                (name == "userName" && value != NOBODY && sweep.meets(Trace::Author, value)).then(|| Some(NOBODY.to_owned()))
            }),
            _ if seen.tag.local() == "absPath" => {
                if sweep.meets(Trace::Folders, &seen.tag.get("url").unwrap_or_default()) {
                    Act::Drop
                } else {
                    Act::Stay
                }
            }
            // The shape of a note.
            _ if seen.tag.name == "v:shape" && sweep.unwanted.contains(&Trace::Comments) => {
                let kind = seen.holds(&["ClientData"]).and_then(|data| data.get("ObjectType"));
                if kind.as_deref() == Some("Note") { Act::Drop } else { Act::Stay }
            }
            _ => people(seen, sweep),
        })?;
        if !file.starts_with("comments") || !sweep.unwanted.contains(&Trace::Author) {
            return Ok(new);
        }
        // Excel begins a note with the name of who wrote it.
        let mut left = new.into_owned();
        let mut names = Vec::new();
        cut(text, |seen| {
            names.extend((seen.own() == "author").then(|| seen.said()).filter(|name| !name.trim().is_empty() && name != NOBODY));
            Act::Stay
        })?;
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        for name in names {
            left = left.replace(&*xml::escaped(&name), NOBODY);
        }
        Ok(Cow::Owned(left))
    }

    /// A sheet of an OpenDocument that goes, and what the others took from it.
    fn unsheeted(&self, seen: &Seen, sweep: &mut Sweep, losses: &mut Vec<String>) -> Option<Act> {
        let mut gone = self.sheets.iter().filter(|(_, goes)| *goes).map(|(title, _)| title.as_str()).peekable();
        gone.peek()?;
        let gone: Vec<_> = gone.collect();
        let names_gone = |address: &str| self.names_gone(address);
        let own = seen.tag.name;
        if own == "table:table" {
            let goes = seen.around(0) == "spreadsheet" && seen.tag.get("name").is_some_and(|title| gone.contains(&&*title));
            return goes.then_some(Act::Drop);
        }
        if own == "table:shapes" || !seen.tag.attributes().any(|(_, value)| names_gone(&value)) {
            return None;
        }
        Some(match own {
            "table:named-range" | "table:named-expression" | "table:database-range" | "table:label-range" => Act::Drop,
            "table:content-validation" | "calcext:condition" | "calcext:conditional-format" => {
                losses.push(NO_RULE.to_owned());
                Act::Drop
            }
            "table:table-cell" | "table:covered-table-cell" => {
                losses.push(NO_FORMULA.to_owned());
                seen.change(|name, value| (xml::local(name) == "formula" && names_gone(value)).then_some(None))
            }
            // The frame of a chart says which cells it follows; the chart itself holds its numbers.
            "draw:object" => {
                seen.change(|name, value| (xml::local(name) == "notify-on-update-of-ranges" && names_gone(value)).then_some(None))
            }
            _ => {
                sweep.is_stuck = true;
                Act::Stay
            }
        })
    }

    fn open_document<'a>(&self, name: &str, text: &'a str, sweep: &mut Sweep, losses: &mut Vec<String>) -> Result<Cow<'a, str>> {
        let file = name.rsplit('/').next().unwrap_or(name);
        if name.contains('/') && file == "content.xml" && self.sheets.iter().any(|(_, goes)| *goes) {
            let own = Element::read(text).ok().and_then(|root| own_numbers(&root, &|address| self.names_gone(address)));
            if let Some(places) = own {
                losses.push(NO_FORMULA.to_owned());
                let mut places = places.into_iter();
                return cut(text, |seen| {
                    seen.change(|name, value| match xml::local(name) {
                        "cell-range-address" if seen.tag.name == "chart:plot-area" => Some(None),
                        "cell-range-address" | "values-cell-range-address" | "label-cell-address" if !value.is_empty() => {
                            Some(places.next())
                        }
                        _ => None,
                    })
                });
            }
        }
        match file {
            "manifest.xml" => cut(text, |seen| {
                let is_gone = seen.tag.local() == "file-entry"
                    && seen.tag.get("full-path").is_some_and(|path| self.gone.contains(&key(&path)));
                if is_gone { Act::Drop } else { Act::Stay }
            }),
            "meta.xml" => about(text, sweep),
            "settings.xml" => cut(text, |seen| {
                let is_printer = seen.tag.get("name").is_some_and(|name| matches!(&*name, "PrinterName" | "PrinterSetup"));
                let said = seen.said();
                if is_printer && !said.trim().is_empty() && sweep.meets(Trace::Other, "printer settings") {
                    Act::Says(String::new())
                } else {
                    Act::Stay
                }
            }),
            _ => cut(text, |seen| {
                if let Some(act) = self.unsheeted(seen, sweep, losses) {
                    return act;
                }
                let look = |name: &str| seen.tag.get(name);
                let goes = match seen.tag.name {
                    "draw:page" if self.hides_it("drawing-page", look("style-name").as_deref()) => {
                        sweep.meets(Trace::Hidden, &seen.said())
                    }
                    "text:span" | "text:p" | "text:h" if !self.hiding.is_empty() => {
                        let family = if seen.tag.name == "text:span" { "text" } else { "paragraph" };
                        let said = || seen.said();
                        self.hides_it(family, look("style-name").as_deref())
                            && !said().trim().is_empty()
                            && sweep.meets(Trace::Hidden, &said())
                    }
                    "text:section" if look("display").as_deref() == Some("none") => sweep.meets(Trace::Hidden, &seen.said()),
                    "office:annotation" => sweep.meets(Trace::Comments, &seen.said()),
                    "office:annotation-end" => sweep.unwanted.contains(&Trace::Comments),
                    "text:tracked-changes" | "table:tracked-changes" => {
                        seen.holds(&["changed-region"]).or_else(|| seen.holds(&["cell-content-change"])).is_some()
                            && sweep.meets(Trace::Changes, "")
                    }
                    "text:change" | "text:change-start" | "text:change-end" => sweep.meets(Trace::Changes, ""),
                    "presentation:notes" => !seen.said().trim().is_empty() && sweep.meets(Trace::Notes, &seen.said()),
                    "text:hidden-text" => sweep.meets(Trace::Hidden, &seen.said()),
                    "dc:creator" | "meta:creator-initials" | "loext:sender-initials" => {
                        let said = seen.said();
                        let is_told = !said.trim().is_empty() && said != NOBODY;
                        return if is_told && sweep.meets(Trace::Author, &said) {
                            Act::Says(NOBODY.to_owned())
                        } else {
                            Act::Stay
                        };
                    }
                    "dc:date" | "meta:date-string" => {
                        let said = seen.said();
                        !said.trim().is_empty() && sweep.meets_within(Trace::Date, &day(&said))
                    }
                    _ => false,
                };
                if goes { Act::Drop } else { Act::Stay }
            }),
        }
    }
}

/// The numbers of the words that the cells of a sheet name.
fn cut_words(text: &str, words: &mut HashSet<usize>) -> Result<()> {
    cut(text, |seen| {
        if seen.own() == "c" && seen.tag.get("t").as_deref() == Some("s") {
            words.extend(seen.parts().last().and_then(|word| word.trim().parse::<usize>().ok()));
        }
        Act::Stay
    })
    .map(drop)
}

/// A chart keeps the numbers that it drew from a hidden sheet, as numbers of its own.
fn charted<'a>(
    text: &'a str,
    names_gone: &impl Fn(&str) -> bool,
    sweep: &mut Sweep,
    losses: &mut Vec<String>,
) -> Result<Cow<'a, str>> {
    let mut within = "";
    let new = cut(text, |seen| {
        let is_source = matches!(seen.own(), "numRef" | "strRef" | "multiLvlStrRef");
        if is_source {
            within = "";
        }
        if !is_source || !seen.parts().first().is_some_and(|formula| names_gone(formula)) {
            return match seen.own() {
                "f" if !within.is_empty() => Act::Drop,
                "numCache" | "strCache" if !within.is_empty() => Act::Unwrap,
                _ => Act::Stay,
            };
        }
        losses.push(NO_FORMULA.to_owned());
        let named = |name: &str| seen.tag.name.replace(seen.tag.local(), name);
        match (seen.own(), seen.around(0), seen.around(1)) {
            (_, "tx", "ser") => {
                let words = seen.parts().get(1).cloned().unwrap_or_default();
                Act::Becomes(format!("<{0}>{1}</{0}>", named("v"), xml::escaped(&words)))
            }
            ("numRef", ..) => {
                within = "numRef";
                Act::Rename(named("numLit"))
            }
            ("strRef", around, _) if around != "tx" => {
                within = "strRef";
                Act::Rename(named("strLit"))
            }
            _ => {
                sweep.is_stuck = true;
                Act::Stay
            }
        }
    })?;
    Ok(Cow::Owned(cut(&new, |seen| people(seen, sweep))?.into_owned()))
}

/// Where in its own table a chart of an OpenDocument has what it draws, for each address in it: the categories lie in the first
/// column, and each row of numbers in one of its own. None when it draws nothing of what goes, or holds its numbers another way.
fn own_numbers(root: &Element, names_gone: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    let chart = root.child("body")?.child("chart")?.child("chart")?;
    let area = chart.child("plot-area")?;
    let series: Vec<_> = area.children().filter(|child| child.is("series")).collect();
    let addresses = |part: &Element| {
        ["values-cell-range-address", "label-cell-address"].map(|name| part.get(name).unwrap_or_default().to_owned())
    };
    if !area.get("cell-range-address").is_some_and(names_gone)
        && !series.iter().flat_map(|part| addresses(part)).any(|place| names_gone(&place))
    {
        return None;
    }
    let table = chart.child("table")?;
    let rows = table.child("table-rows")?.children().filter(|child| child.is("table-row")).count();
    let columns = table.child("table-rows")?.child("table-row")?.children().filter(|child| child.is("table-cell")).count();
    let is_plain =
        series.iter().all(|part| part.child("domain").is_none()) && columns == series.len() + 1 && columns <= 26 && rows > 0;
    if !is_plain {
        return None;
    }
    let mut places = Vec::new();
    let mut next = 0;
    fn look(part: &Element, rows: usize, next: &mut u8, places: &mut Vec<String>) {
        let last = rows + 1;
        if part.is("series") {
            *next += 1;
            let column = char::from(b'A' + *next);
            // In the order in which they stand.
            for (name, value) in &part.attributes {
                match xml::local(name) {
                    "values-cell-range-address" if !value.is_empty() => {
                        places.push(format!("local-table.${column}$2:.${column}${last}"))
                    }
                    "label-cell-address" if !value.is_empty() => places.push(format!("local-table.${column}$1")),
                    _ => {}
                }
            }
        } else if !part.is("plot-area") && part.get("cell-range-address").is_some_and(|place| !place.is_empty()) {
            places.push(format!("local-table.$A$2:.$A${last}"));
        }
        part.children().for_each(|child| look(child, rows, next, places));
    }
    look(area, rows, &mut next, &mut places);
    Some(places)
}

/// A picture, a film or another document in this one.
fn inner(before: &[u8], ending: &str, sweep: &mut Sweep, losses: &mut Vec<String>, depth: usize) -> Vec<u8> {
    let Some(kind) = Kind::ending(ending) else { return before.to_vec() };
    let is_damaged = |sweep: &mut Sweep| {
        // One that no program reads can still tell something.
        sweep.is_stuck |= !sweep.unwanted.is_empty();
        before.to_vec()
    };
    if can(kind) && depth < DEEPEST {
        let mut out = std::io::Cursor::new(Vec::new());
        let count = losses.len();
        return match within(before.to_vec(), Some(&mut out), sweep, depth + 1) {
            Ok(_) if sweep.unwanted.is_empty() => before.to_vec(),
            Ok(more) => {
                losses.truncate(count);
                losses.extend(more);
                out.into_inner()
            }
            Err(_) => is_damaged(sweep),
        };
    }
    if playing::can(kind) {
        return playing::swept_in_memory(before, kind, sweep).unwrap_or_else(|| is_damaged(sweep));
    }
    // Pictures can have the ending of another kind.
    let kind = match before {
        [0xFF, 0xD8, 0xFF, ..] => Kind::Jpeg,
        [0x89, b'P', b'N', b'G', ..] => Kind::Png,
        _ if picture::can(kind) => kind,
        _ => return before.to_vec(),
    };
    picture::swept(kind, before, sweep).unwrap_or_else(|| is_damaged(sweep))
}

fn in_utf8(text: &str) -> Cow<'_, str> {
    let head = text.find("?>").map_or("", |end| &text[..end]);
    let Some(from) = head.find("encoding=") else { return text.into() };
    let quote = head[from + 9..].chars().next().unwrap_or('"');
    let end = head[from + 10..].find(quote).map_or(head.len(), |end| from + 11 + end);
    Cow::Owned(format!("{}encoding=\"UTF-8\"{}", &text[..from], &text[end..]))
}

/// Whether an address or a formula of an OpenDocument speaks of a sheet: `$Sheet.A1` or `'My sheet'.A1`.
fn names_open_sheet(formula: &str, title: &str) -> bool {
    let formula = formula.to_lowercase();
    let quoted = format!("'{}'.", title.replace('\'', "''")).to_lowercase();
    let plain = format!("{}.", title.to_lowercase());
    let is_begin = |before: &str| !before.ends_with(|sign: char| sign.is_alphanumeric() || "_.'".contains(sign));
    formula.contains(&quoted) || formula.match_indices(&plain).any(|(at, _)| is_begin(&formula[..at]))
}

/// Whether a formula speaks of a sheet.
fn names_sheet(formula: &str, title: &str) -> bool {
    let quoted = format!("'{}'!", title.replace('\'', "''")).to_lowercase();
    let plain = format!("{}!", title.to_lowercase());
    let formula = formula.to_lowercase();
    formula.contains(&quoted)
        || formula.match_indices(&plain).any(|(at, _)| !formula[..at].ends_with(|sign: char| sign.is_alphanumeric() || "_.'".contains(sign)))
        // Several sheets in a row are named by the first and the last.
        || formula.contains(&format!("{}:", title.to_lowercase())) && formula.contains('!')
}

fn words_of(text: &str) -> String {
    let mut said = String::new();
    let looked = cut(text, |seen| {
        if matches!(seen.tag.local(), "t" | "text") && seen.holds(&["t"]).is_none() {
            let words = seen.said();
            if !words.trim().is_empty() {
                said += if said.is_empty() { "" } else { " " };
                said += words.trim();
            }
        }
        Act::Stay
    });
    looked.map(|_| said).unwrap_or_default()
}

/// The words that somebody wrote below a slide, without its number.
fn notes(parts: &Parts, name: &str) -> String {
    let Ok(text) = parts.text(name) else { return String::new() };
    let mut said = String::new();
    let _ = cut(&text, |seen| {
        if seen.own() == "sp"
            && seen.holds(&["nvSpPr", "nvPr", "ph"]).is_some_and(|place| place.get("type").as_deref() == Some("body"))
        {
            said += seen.said().trim();
        }
        Act::Stay
    });
    said
}

fn holds_notes(parts: &Parts, name: &str) -> bool {
    let Ok(text) = parts.text(name) else { return true };
    let mut found = false;
    let _ = cut(&text, |seen| {
        found |= matches!(seen.tag.local(), "comment" | "cm" | "threadedComment");
        Act::Stay
    });
    found
}

/// What changes places when somebody refuses instead of accepting.
const OPPOSITES: [(&str, &str); 5] =
    [("ins", "del"), ("moveTo", "moveFrom"), ("cellIns", "cellDel"), ("delText", "t"), ("delInstrText", "instrText")];

fn turned(text: &str) -> Result<Cow<'_, str>> {
    cut(text, |seen| {
        let own = seen.own();
        let whole = &text[seen.from()..][..length_of(&text[seen.from()..])];
        let prefix = seen.tag.name.strip_suffix(own).unwrap_or_default();
        let opposite = OPPOSITES.iter().find_map(|&(one, other)| match own {
            _ if own == one => Some(other),
            // Text and fields that nobody deleted stay what they are.
            _ if own == other && !matches!(other, "t" | "instrText") => Some(one),
            _ => None,
        });
        if let Some(opposite) = opposite {
            return if own.starts_with("del") && own != "del" {
                let (before, after) = whole.split_at(whole.rfind("</").unwrap_or(whole.len()));
                let end = if after.is_empty() { String::new() } else { format!("</{prefix}{opposite}>") };
                Act::Becomes(format!("{}{end}", before.replacen(own, opposite, 1)))
            } else {
                Act::Rename(format!("{prefix}{opposite}"))
            };
        }
        let change = format!("{own}Change");
        let Some((_, place)) = (!own.is_empty()).then(|| find(whole, &[change.as_str()])).flatten() else { return Act::Stay };
        let change = &whole[place];
        let old = find(change, &[own]).map_or("", |(_, place)| inner_of(&change[place]));
        // What the old look does not tell of stays: it did not change, or changed on its own.
        let kept = |names: &[&str]| -> Result<String> {
            let mut all = String::new();
            for name in names {
                let mut from = 0;
                let inside = inner_of(whole);
                while let Some(length) = inside.get(from..).map(length_of).filter(|&length| length > 0) {
                    let one = &inside[from..from + length];
                    let is_it = one.trim_start().strip_prefix('<').is_some_and(|rest| {
                        rest.strip_prefix(prefix)
                            .and_then(|rest| rest.strip_prefix(name))
                            .is_some_and(|rest| rest.starts_with([' ', '/', '>']))
                    });
                    if is_it {
                        all += &turned(one)?;
                    }
                    from += length;
                }
            }
            Ok(all)
        };
        let both = kept(&["ins", "del", "moveFrom", "moveTo", "headerReference", "footerReference"])
            .and_then(|first| Ok((first, kept(&["rPr", "sectPr", "cellIns", "cellDel", "cellMerge"])?)));
        let Ok((first, last)) = both else { return Act::Stay };
        let (first, last) = if own == "trPr" { (String::new(), last + &first) } else { (first, last) };
        Act::Becomes(format!("<{prefix}{own}>{first}{old}{last}</{prefix}{own}>"))
    })
}

/// What stands between the beginning and the end of an element.
fn inner_of(text: &str) -> &str {
    let mut reader = xml::Reader::new(text);
    let begin = reader.turn().map_or(text.len(), |_| reader.at());
    let end = text.rfind("</").unwrap_or(begin);
    text.get(begin..end).unwrap_or_default()
}

const CHANGED: [&str; 10] =
    ["ins", "del", "moveFrom", "moveTo", "rPrChange", "pPrChange", "sectPrChange", "tblPrChange", "trPrChange", "tcPrChange"];

fn has_changes(parts: &Parts, name: &str) -> bool {
    parts.text(name).is_ok_and(|text| CHANGED.iter().any(|kind| text.contains(&format!(":{kind} "))))
}

/// What a document says of itself.
fn about<'a>(text: &'a str, sweep: &mut Sweep) -> Result<Cow<'a, str>> {
    cut(text, |seen| {
        let said = seen.said();
        let trace = match seen.tag.local() {
            _ if said.trim().is_empty() && seen.tag.local() != "template" => return Act::Stay,
            "creator" | "lastModifiedBy" | "initial-creator" | "printed-by" => Trace::Author,
            "created" | "modified" | "lastPrinted" | "creation-date" | "date" | "print-date" => {
                return if sweep.meets(Trace::Date, &day(&said)) { Act::Drop } else { Act::Stay };
            }
            "title" => Trace::Title,
            "subject" | "description" => Trace::Caption,
            "keywords" | "keyword" | "category" => Trace::Keywords,
            "revision" | "editing-cycles" | "editing-duration" => Trace::History,
            "generator" => Trace::Program,
            "contentStatus" | "identifier" | "version" | "user-defined" => Trace::Other,
            "template" => {
                let place = seen.tag.get("href").unwrap_or_default();
                return if !place.is_empty() && sweep.meets(Trace::Folders, &place) { Act::Drop } else { Act::Stay };
            }
            _ => return Act::Stay,
        };
        if sweep.meets(trace, &said) { Act::Drop } else { Act::Stay }
    })
}

/// `hides` says that a slide or a sheet goes, whose title stands here once more.
fn about_the_program<'a>(text: &'a str, hides: bool, sweep: &mut Sweep) -> Result<Cow<'a, str>> {
    cut(text, |seen| {
        let said = seen.said();
        let trace = match seen.own() {
            _ if said.trim().is_empty() => return Act::Stay,
            "TitlesOfParts" | "HeadingPairs" if hides => return Act::Drop,
            "Application" | "AppVersion" => Trace::Program,
            "Company" | "Manager" => Trace::Author,
            "TotalTime" if said.trim() != "0" => Trace::History,
            "HyperlinkBase" => Trace::Folders,
            // Everybody has this one.
            "Template" if !said.starts_with("Normal") => Trace::Other,
            _ => return Act::Stay,
        };
        if sweep.meets(trace, &said) { Act::Drop } else { Act::Stay }
    })
}

/// `2019-03-04T05:06:07Z` with a space, and without parts of a second.
fn day(said: &str) -> String {
    let said = said.trim().replacen('T', " ", 1);
    said.split(['.', 'Z', '+']).next().unwrap_or_default().to_owned()
}

/// Names and days beside a note, a change or a list of people.
fn people(seen: &Seen, sweep: &mut Sweep) -> Act {
    match seen.own() {
        "author" if !seen.said().trim().is_empty() && seen.said() != NOBODY => {
            return if sweep.meets(Trace::Author, &seen.said()) { Act::Says(NOBODY.to_owned()) } else { Act::Stay };
        }
        _ => {}
    }
    let is_person = matches!(seen.tag.local(), "person" | "cmAuthor" | "author" | "presenceInfo");
    seen.change(|name, value| match xml::local(name) {
        _ if value.is_empty() || value == NOBODY => None,
        "author" => sweep.meets(Trace::Author, value).then(|| Some(NOBODY.to_owned())),
        "name" | "displayName" if is_person => sweep.meets(Trace::Author, value).then(|| Some(NOBODY.to_owned())),
        "initials" if value != &NOBODY[..1] => sweep.meets_within(Trace::Author, value).then(|| Some(NOBODY[..1].to_owned())),
        "userId" if is_person => sweep.meets_within(Trace::Author, value).then(|| Some(NOBODY.to_owned())),
        "date" | "dateUtc" | "dt" | "dT" | "created"
            if value.starts_with(|sign: char| sign.is_ascii_digit()) && value.contains('T') =>
        {
            sweep.meets_within(Trace::Date, &day(value)).then_some(None)
        }
        _ => None,
    })
}

/// A part of a document of Word. Taking away its changes accepts them, as Word does.
fn written<'a>(text: &'a str, sweep: &mut Sweep) -> Result<Cow<'a, str>> {
    let first = cut(text, |seen| {
        let own = seen.own();
        let is_mark = seen.around(0) == "rPr" && seen.around(1) == "pPr";
        let goes = match own {
            "ins" | "moveTo" => return if sweep.meets(Trace::Changes, "") { Act::Unwrap } else { people(seen, sweep) },
            // The end of a paragraph that goes: `joined` brings the next one up.
            "del" | "moveFrom" if is_mark => {
                sweep.meets(Trace::Changes, "");
                false
            }
            "del" | "moveFrom" => sweep.meets(Trace::Changes, ""),
            "tr" if seen.holds(&["trPr", "del"]).is_some() => sweep.meets(Trace::Changes, ""),
            // A table without rows would be a broken one.
            "tbl" if loses_every_row(&text[seen.from()..]) => sweep.meets(Trace::Changes, ""),
            "tc" if seen.holds(&["tcPr", "cellDel"]).is_some() => sweep.meets(Trace::Changes, ""),
            "cellIns" | "cellMerge" | "numberingChange" => sweep.meets(Trace::Changes, ""),
            _ if own.ends_with("PrChange") || own == "tblGridChange" || own == "tblPrExChange" => sweep.meets(Trace::Changes, ""),
            _ if own.starts_with("moveFromRange") || own.starts_with("moveToRange") => sweep.unwanted.contains(&Trace::Changes),
            _ if own.starts_with("customXml") && own.contains("Range") => sweep.unwanted.contains(&Trace::Changes),
            "commentRangeStart" | "commentRangeEnd" | "commentReference" => sweep.unwanted.contains(&Trace::Comments),
            "r" if is_hidden(seen) => sweep.meets(Trace::Hidden, &seen.said()),
            "rsids" => sweep.meets(Trace::History, ""),
            _ => false,
        };
        if goes {
            return Act::Drop;
        }
        let act = people(seen, sweep);
        // Word marks every piece with the hour that it was typed in.
        let marks = seen
            .change(|name, _| (xml::local(name).starts_with("rsid") && sweep.unwanted.contains(&Trace::History)).then_some(None));
        match (act, marks) {
            (Act::Changes(mut one), Act::Changes(more)) => {
                one.extend(more);
                Act::Changes(one)
            }
            (Act::Stay, marks) => marks,
            (act, _) => act,
        }
    })?;
    if sweep.unwanted.contains(&Trace::Changes) { Ok(Cow::Owned(joined(&first)?)) } else { Ok(first) }
}

fn loses_every_row(table: &str) -> bool {
    let mut reader = xml::Reader::new(table);
    let mut has_rows = false;
    loop {
        let from = reader.at();
        match reader.turn() {
            Ok(Some(xml::Event::Begin(tag))) if reader.depth() == 2 => {
                if tag.local() == "tr" {
                    has_rows = true;
                    if find(&table[from..], &["trPr", "del"]).is_none() {
                        return false;
                    }
                }
                if reader.skip().is_err() {
                    return false;
                }
            }
            Ok(Some(xml::Event::End(_))) if reader.depth() == 0 => return has_rows,
            Ok(Some(_)) => {}
            _ => return false,
        }
    }
}

fn is_hidden(seen: &Seen) -> bool {
    let is_on = |tag: xml::Tag| !matches!(tag.get("val").as_deref(), Some("0" | "false" | "off"));
    seen.holds(&["rPr", "vanish"]).is_some_and(is_on) && !seen.said().trim().is_empty()
}

/// Joins each paragraph whose end was deleted with the one behind it, which keeps its own look.
fn joined(text: &str) -> Result<String> {
    let mut changes = Vec::new();
    // Where a joined paragraph begins, and where the next part of it has to stand.
    let mut open: Option<(usize, usize)> = None;
    cut(text, |seen| {
        if seen.own() != "p" {
            return Act::Stay;
        }
        let from = seen.from();
        let whole = &text[from..];
        let end = from + length_of(whole);
        let settings = find(whole, &["pPr"]).map(|(_, place)| place);
        let marks: Vec<_> =
            ["del", "moveFrom"].iter().filter_map(|kind| find(whole, &["pPr", "rPr", kind])).map(|(_, place)| place).collect();
        let head = settings.as_ref().map_or_else(|| whole.find('>').map_or(0, |end| end + 1), |place| place.end);
        let has_next = text[end..]
            .trim_start()
            .strip_prefix('<')
            .is_some_and(|rest| rest.strip_prefix(seen.tag.name).is_some_and(|rest| rest.starts_with(['>', ' '])));
        let goes_on = !marks.is_empty() && has_next;
        let is_awaited = open.filter(|(_, next)| *next == from);
        if goes_on || is_awaited.is_some() {
            changes.push((from..from + head, String::new()));
        }
        if goes_on {
            let last = from + whole[..end - from].rfind("</").unwrap_or(end - from);
            changes.push((last..end, String::new()));
            let next = end + (text[end..].len() - text[end..].trim_start().len());
            open = Some((is_awaited.map_or(from, |(begin, _)| begin), next));
        } else {
            let gone = marks.into_iter().map(|place| (place, String::new())).collect::<Vec<_>>();
            if let Some((begin, _)) = is_awaited {
                let head = applied(&whole[..head], gone).into_owned();
                if let Some(head) = head.strip_suffix("/>").filter(|_| settings.is_none()) {
                    changes.push((begin..begin, format!("{head}>")));
                    changes.push((end..end, format!("</{}>", seen.tag.name)));
                } else {
                    changes.push((begin..begin, head));
                }
                open = None;
            } else {
                changes.extend(gone.into_iter().map(|(place, new)| (from + place.start..from + place.end, new)));
            }
        }
        Act::Stay
    })?;
    Ok(applied(text, changes).into_owned())
}

/// How long the element is that the text begins with.
fn length_of(text: &str) -> usize {
    let mut reader = xml::Reader::new(text);
    let is_whole = reader.turn().and_then(|_| reader.skip()).is_ok();
    if is_whole { reader.at() } else { text.len() }
}
