mod binding;
mod blackening;
mod comparing;
mod folders;
mod looking;
mod pasting;
mod recovering;
mod showing;

use std::io::{IsTerminal, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs, io};

use clap::Parser;
use converter::aside;
use converter::bytes;
use converter::convert::{Goal, Job, Password, Report, convert, jobs, offers_of};
use converter::error::Error;
use converter::form::{Area, Rules};
use converter::kind::Kind;
use converter::media::{Frames, Look, read_part, read_time, shares, size};
use converter::pdf::Choices;
use converter::qr::{Code, Level};
use converter::scanned::{Fix, Wish};
use converter::speech::Care;
use converter::touch::Touch;
use converter::traces::{self, Trace};

/// Converts pictures, sound, video and archives, AI and PDF files to CorelDRAW drawings, and Procreate files to layered PSD files or pictures.
/// Says what was lost. `converter bind` makes one PDF of many files, `converter split` many of one, `converter paste` a file of what was copied.
#[derive(Parser)]
struct Options {
    /// A file, or a folder of them
    input: PathBuf,
    /// The folder for the results
    #[arg(required_unless_present_any = ["what", "traces"])]
    output: Option<PathBuf>,
    /// The ending the results should have, such as mp4; AI and PDF files become cdr without it, Procreate files psd
    #[arg(long, value_name = "ENDING", value_parser = ending)]
    to: Option<Kind>,
    /// The most each result may weigh, such as 20MB; the quality goes down only as far as it has to
    #[arg(long, value_name = "SIZE", value_parser = weight)]
    under: Option<u64>,
    /// The most all results together may weigh, for files that go into one message
    #[arg(long, value_name = "SIZE", value_parser = weight, conflicts_with = "under")]
    all_under: Option<u64>,
    /// What a form asks of a photo, in its own words: "600x600 pixels, at most 240 KB, JPG"
    #[arg(long, value_name = "RULES", conflicts_with_all = ["under", "all_under"])]
    form: Option<String>,
    /// The part of the photo the form gets: its left edge, top edge, width and height in percent, such as 10,0,50,100
    #[arg(long, requires = "form")]
    area: Option<Area>,
    /// Only say what each file is, whatever its name says
    #[arg(long)]
    what: bool,
    /// Replace results that are already in the output folder
    #[arg(long)]
    overwrite: bool,
    /// Write all text as curves: it looks right without its fonts and cannot be edited as text (AI and PDF files)
    #[arg(long)]
    text_as_curves: bool,
    /// Make a straight page of a photo of a sheet of paper, as PDF unless --to names another kind
    #[arg(long, conflicts_with_all = ["under", "all_under", "form"])]
    straighten: bool,
    /// Make a PDF whose scanned or photographed text can be found and copied; it looks the same
    #[arg(long, conflicts_with_all = ["under", "all_under", "form"])]
    searchable: bool,
    /// Take the background out of a picture, so that only what it shows is left; a PNG unless --to names another kind
    #[arg(long, conflicts_with_all = ["straighten", "searchable", "qr", "bars", "matrix", "recovery"])]
    no_background: bool,
    /// Make a picture 2 or 4 times as wide and as high, with finer detail than it has
    #[arg(long, value_name = "TIMES", value_parser = ["2", "4"], conflicts_with_all = ["straighten", "searchable", "qr", "bars", "matrix", "recovery"])]
    enlarge: Option<String>,
    /// The language of scanned or photographed text, such as en or tr; without it that is found out
    #[arg(long, value_name = "LANGUAGE")]
    language: Option<String>,
    /// Write something else for a word of a scan that becomes a document, by the numbers `converter look` gives it, such as
    /// 0:12:3=285.50; may be given more than once
    #[arg(long, value_name = "PAGE:LINE:WORD=TEXT")]
    correct: Vec<Fix>,
    /// Let the lines of a scan that becomes a document end where they do on its pages; without it the text flows anew
    #[arg(long)]
    same_lines: bool,
    /// Draw a sound as how loud it is from moment to moment, not as its tones
    #[arg(long, conflicts_with_all = ["under", "all_under", "form", "straighten", "searchable"])]
    wave: bool,
    /// What is seen while a sound plays that becomes a video; without it that is its own cover
    #[arg(long, value_name = "FILE", conflicts_with_all = ["form", "straighten", "searchable"])]
    picture: Option<PathBuf>,
    /// Take the picture of a video that is shown at this time, such as 1:23.5; without it the best one is taken
    #[arg(long, value_name = "TIME", value_parser = time, conflicts_with_all = ["form", "straighten", "searchable"])]
    at: Option<f64>,
    /// Take a picture of a video every so many seconds, into a folder; 0 takes all of them
    #[arg(long, value_name = "SECONDS", value_parser = time, conflicts_with_all = ["at", "form", "straighten", "searchable"])]
    every: Option<f64>,
    /// Put small pictures from all over a video on one sheet, each with its time: as many as suit it, or so many
    #[arg(long, value_name = "COUNT", num_args = 0..=1, require_equals = true, conflicts_with_all = ["at", "every", "form", "straighten", "searchable"])]
    sheet: Option<Option<usize>>,
    /// Let a video go on moving as a picture: a GIF, WebP, PNG or AVIF
    #[arg(long, conflicts_with_all = ["at", "every", "sheet", "form", "straighten", "searchable"])]
    moving: bool,
    /// Take only this part of a sound or a video, such as 0:12.4-0:38.1, or 1:05- for all from there on. Without --to the kind stays
    #[arg(long, value_name = "FROM-TO", value_parser = part,
        conflicts_with_all = ["at", "form", "straighten", "searchable", "unpack", "subtitles", "qr", "bars", "matrix"])]
    part: Option<(f64, Option<f64>)>,
    /// Put what is in an archive into a folder of its name
    #[arg(long, conflicts_with_all = ["to", "under", "all_under", "form", "straighten", "searchable"])]
    unpack: bool,
    /// How many pictures a second the video has, for SUB subtitles, which count in them
    #[arg(long, value_name = "NUMBER", value_parser = rate)]
    rate: Option<f64>,
    /// Put these subtitles into the video, as a track that players show or not; may be given more than once
    #[arg(long, value_name = "FILE", conflicts_with_all = ["form", "straighten", "searchable", "wave", "unpack"])]
    subtitles: Vec<PathBuf>,
    /// Make a QR code of a text or a link, as SVG unless --to names PNG or PDF, or read the codes in a picture. How much of
    /// the code may be lost: L 7 %, M 15 %, Q 25 %, H 30 %
    #[arg(long, value_name = "LEVEL", value_parser = level, num_args = 0..=1, require_equals = true, default_missing_value = "M",
        conflicts_with_all = ["under", "all_under", "form", "straighten", "searchable", "wave", "unpack", "subtitles"])]
    qr: Option<Level>,
    /// Make a bar code of a text, as SVG unless --to names PNG or PDF: that of goods for their numbers, else Code 128
    #[arg(long, conflicts_with_all = ["qr", "under", "all_under", "form", "straighten", "searchable", "wave", "unpack", "subtitles"])]
    bars: bool,
    /// The same with a Data Matrix code, the small square on goods and medicines
    #[arg(long, conflicts_with_all = ["qr", "bars", "under", "all_under", "form", "straighten", "searchable", "wave", "unpack", "subtitles"])]
    matrix: bool,
    /// Which voice of Windows reads a document out when it becomes a sound, such as Zira; without it one for the language of the text
    #[arg(long, value_name = "NAME")]
    voice: Option<String>,
    /// Write down what is said in a sound or a video, with --to txt, srt or another kind of subtitles: fast, accurate or
    /// very-accurate. Without it a video gives the subtitles it has, and speech is written down accurately
    #[arg(long, value_name = "CARE", value_parser = care, conflicts_with_all = ["under", "all_under", "form", "straighten", "searchable", "subtitles", "qr", "unpack"])]
    listen: Option<Care>,
    /// Take only this sound track of a file that has several, counted from 1. Without it a sound is made of the first one, and a
    /// video keeps all
    #[arg(long, value_name = "NUMBER", value_parser = clap::value_parser!(u16).range(1..), conflicts_with = "subtitles")]
    sound: Option<u16>,
    /// Keep at most so many colours of a picture that becomes a drawing of lines and areas; without it as many as it has
    #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u16).range(1..=64))]
    colours: Option<u16>,
    /// Read the password of a locked archive from the standard input, one line; nothing shows or keeps it
    #[arg(long)]
    password_from_input: bool,
    /// Put a small file beside each result that gives the original back with it, byte by byte; `converter recover` does that
    #[arg(long, conflicts_with_all = ["remove", "unpack", "form"])]
    recovery: bool,
    /// Only say what each file tells about whoever made it, and how
    #[arg(long)]
    traces: bool,
    /// Take this out of the result, named as --traces names it; may be given more than once. Without --to the kind stays
    #[arg(long, value_name = "TRACE", value_parser = trace)]
    remove: Vec<Trace>,
    /// Take a document of Word as it was before the changes that are marked in it, instead of accepting them
    #[arg(long)]
    refuse_changes: bool,
    /// Leave this layer of a design file out, named as the list of losses names it; may be given more than once
    #[arg(long, value_name = "LAYER")]
    without: Vec<String>,
}

fn main() -> ExitCode {
    if aside::has_helped() {
        return ExitCode::SUCCESS;
    }
    let words: Vec<_> = env::args_os().collect();
    if let Some(code) = binding::asked(&words)
        .or_else(|| showing::asked(&words))
        .or_else(|| pasting::asked(&words))
        .or_else(|| comparing::asked(&words))
        .or_else(|| recovering::asked(&words))
        .or_else(|| blackening::asked(&words))
        .or_else(|| folders::asked(&words))
        .or_else(|| looking::asked(&words))
    {
        return code;
    }
    let options = Options::parse_from(words);
    if options.traces {
        return each(&options.input, |file| {
            for found in traces::of(file)? {
                let value: Vec<_> = found.value.split_whitespace().collect();
                println!("{}: {}: {}", file.display(), found.trace.name(), value.join(" "));
            }
            Ok(())
        });
    }
    let Some(output) = options.output.filter(|_| !options.what) else {
        return tell(&options.input);
    };
    if !options.subtitles.is_empty() && options.input.is_dir() {
        eprintln!("subtitles belong to one video, and {} is a folder", options.input.display());
        return ExitCode::FAILURE;
    }
    let form = options.form.as_deref().map(Rules::read);
    if let Some(rules) = &form {
        rules.unread.iter().for_each(|piece| eprintln!("not understood: {piece}"));
        if rules.is_empty() {
            eprintln!("nothing a photo can be measured by was found in these rules");
            return ExitCode::FAILURE;
        }
    }
    let password = match options.password_from_input.then(typed).transpose() {
        Ok(password) => password,
        Err(error) => {
            eprintln!("the password could not be read: {error}");
            return ExitCode::FAILURE;
        }
    };
    let goal = Goal {
        kind: options.to,
        limit: options.under.or(options.all_under),
        form,
        area: options.area,
        choices: Choices { text_as_curves: options.text_as_curves, ..Choices::default() },
        searchable: options.searchable,
        straighten: options.straighten,
        touch: Touch {
            no_ground: options.no_background,
            times: options.enlarge.map_or(1, |times| if times == "4" { 4 } else { 2 }),
        },
        look: if options.wave { Look::Wave } else { Look::Map },
        frames: match (options.at, options.every) {
            (Some(second), _) => Frames::At(second),
            (_, Some(seconds)) => Frames::Every(seconds),
            _ if let Some(count) = options.sheet => Frames::Sheet(count),
            _ if options.moving => Frames::Moving,
            _ => Frames::Best,
        },
        part: options.part,
        sound: options.sound.map(|number| usize::from(number) - 1),
        colours: options.colours.map(usize::from),
        picture: options.picture,
        unpack: options.unpack,
        rate: options.rate,
        subtitles: options.subtitles,
        voice: options.voice,
        care: options.listen,
        code: options.qr.map(Code::Qr).or(options.bars.then_some(Code::Bars)).or(options.matrix.then_some(Code::Matrix)),
        password,
        without: options.without,
        untold: options.remove,
        reading: Wish { language: options.language, fixes: options.correct, keeps_lines: options.same_lines },
        refuses_changes: options.refuse_changes,
        recovery: options.recovery,
        only_first: false,
        written_report: true,
    };
    let jobs = match jobs(&options.input, &goal) {
        Ok(jobs) if !jobs.is_empty() => jobs,
        Ok(_) => {
            let wanted = goal.kind.map_or("anything without --to".into(), |kind| kind.to_string());
            eprintln!("no file in {} can become {wanted}", options.input.display());
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("{}: {error}", options.input.display());
            return ExitCode::FAILURE;
        }
    };
    let mut failed = 0;
    let limits = limits(&jobs, options.under, options.all_under);
    for (job, limit) in jobs.iter().zip(limits) {
        let file = &job.input;
        let goal = Goal { limit, ..goal.clone() };
        match convert(job, &output, options.overwrite, &goal, &show) {
            Ok(Report { output, bytes_before, bytes_after, losses, recovery, .. }) => {
                let lost = if losses.is_empty() { "nothing lost".into() } else { format!("{} losses", losses.len()) };
                let sizes = format!("{} (was {})", bytes::told(bytes_after), bytes::told(bytes_before));
                println!("{}: converted, {lost}; {}, {sizes}", file.display(), output.display());
                if let Some((path, bytes)) = recovery {
                    println!("  it gives the original back with {}, {}", path.display(), bytes::told(bytes));
                }
                for loss in losses {
                    println!("  {}: {}", if loss.layer.is_empty() { "document" } else { &loss.layer }, loss.what);
                }
                if let Some(rules) = &goal.form {
                    check(rules, &output);
                }
            }
            Err(error) => {
                failed += 1;
                eprintln!("{}: not converted, {error}{}", file.display(), instead(&error, file));
            }
        }
    }
    if failed > 0 {
        eprintln!("{failed} of {} files were not converted", jobs.len());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Only for someone who watches; a log would fill with it.
fn show(done: f32) -> ControlFlow<()> {
    let mut screen = io::stderr();
    if screen.is_terminal() {
        let _ = write!(screen, "{:3.0} %\r", done * 100.0);
    }
    ControlFlow::Continue(())
}

fn typed() -> io::Result<Password> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    line.truncate(line.trim_end_matches(['\r', '\n']).len());
    Ok(Password::new(line))
}

fn ending(text: &str) -> Result<Kind, String> {
    Kind::ending(text).ok_or_else(|| "no kind of file the converter knows ends this way".into())
}

/// What a refused file can become.
fn instead(error: &Error, file: &Path) -> String {
    let (Error::CannotBecome { from, .. } | Error::Undecided(from)) = error else { return String::new() };
    let endings: Vec<_> = offers_of(*from, file).into_iter().map(|kind| format!(".{}", kind.endings()[0])).collect();
    if endings.is_empty() { String::new() } else { format!("; it can become {}", endings.join(", ")) }
}

/// Measures the finished file once more, rule by rule.
fn check(rules: &Rules, file: &Path) {
    let measured = || Ok::<_, Error>((size(file)?, fs::metadata(file)?.len(), Kind::of(file)?));
    match measured() {
        Ok((size, bytes, kind)) => {
            for (rule, kept) in rules.answers(size, bytes, kind) {
                println!("  {}: {rule}", if kept { "kept" } else { "NOT KEPT" });
            }
        }
        Err(error) => println!("  NOT KEPT: the result could not be measured, {error}"),
    }
}

fn time(text: &str) -> Result<f64, String> {
    read_time(text).ok_or_else(|| "a time looks like 12.5, 1:23 or 1:02:03".into())
}

fn part(text: &str) -> Result<(f64, Option<f64>), String> {
    read_part(text).ok_or_else(|| "a part looks like 0:12.4-0:38.1, or 1:05- for all from there on".into())
}

fn weight(text: &str) -> Result<u64, String> {
    bytes::read(text).ok_or_else(|| "a size looks like 500KB, 20MB or 1.5GB".into())
}

fn care(text: &str) -> Result<Care, String> {
    let known = ["fast", "accurate", "very-accurate"].into_iter().zip(Care::ALL).find(|(name, _)| *name == text);
    known.map(|(_, care)| care).ok_or_else(|| "speech is written down fast, accurate or very-accurate".into())
}

fn level(text: &str) -> Result<Level, String> {
    Level::named(text).ok_or_else(|| "a QR code has the level L, M, Q or H".into())
}

fn rate(text: &str) -> Result<f64, String> {
    let rate = text.replace(',', ".").parse().ok().filter(|rate| (1.0..=1000.0).contains(rate));
    rate.ok_or_else(|| "a video has a number such as 23.976 or 25 pictures a second".into())
}

/// What each of the results may weigh.
fn limits(jobs: &[Job], each: Option<u64>, all: Option<u64>) -> Vec<Option<u64>> {
    let Some(all) = all else { return vec![each; jobs.len()] };
    let sizes: Vec<_> = jobs.iter().map(|job| fs::metadata(&job.input).map_or(0, |data| data.len())).collect();
    shares(all, &sizes).into_iter().map(Some).collect()
}

fn trace(text: &str) -> Result<Trace, String> {
    let names = || Trace::ALL.iter().map(|trace| trace.name()).collect::<Vec<_>>().join(", ");
    Trace::named(text).ok_or_else(|| format!("a file can tell {}", names()))
}

fn tell(input: &Path) -> ExitCode {
    each(input, |file| {
        match Kind::of(file)? {
            Some(kind) if kind.suits(file) => println!("{}: {kind}", file.display()),
            Some(kind) => println!("{}: {kind}, usually named .{}", file.display(), kind.endings()[0]),
            None => println!("{}: unknown", file.display()),
        }
        Ok(())
    })
}

/// Goes over a file, or over each in a folder. A fault in one does not end the work on the others.
fn each(input: &Path, tell: impl Fn(&Path) -> Result<(), Error>) -> ExitCode {
    let files = match files(input) {
        Ok(files) => files,
        Err(error) => {
            eprintln!("{}: {error}", input.display());
            return ExitCode::FAILURE;
        }
    };
    let mut code = ExitCode::SUCCESS;
    for file in files {
        if let Err(error) = tell(&file) {
            eprintln!("{}: {error}", file.display());
            code = ExitCode::FAILURE;
        }
    }
    code
}

fn files(input: &Path) -> io::Result<Vec<PathBuf>> {
    if !input.is_dir() {
        return Ok(vec![input.to_owned()]);
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(input)? {
        let path = entry?.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}
