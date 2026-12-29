//! What subtitles are called: their language and what they are for, in the names of files and in the tracks of videos.

use std::path::Path;

/// The short name, the long one, the older long one where it differs, and the English word.
const LANGUAGES: [(&str, &str, &str, &str); 78] = [
    ("af", "afr", "", "Afrikaans"),
    ("ar", "ara", "", "Arabic"),
    ("az", "aze", "", "Azerbaijani"),
    ("be", "bel", "", "Belarusian"),
    ("bg", "bul", "", "Bulgarian"),
    ("bn", "ben", "", "Bengali"),
    ("bs", "bos", "", "Bosnian"),
    ("ca", "cat", "", "Catalan"),
    ("cs", "ces", "cze", "Czech"),
    ("cy", "cym", "wel", "Welsh"),
    ("da", "dan", "", "Danish"),
    ("de", "deu", "ger", "German"),
    ("el", "ell", "gre", "Greek"),
    ("en", "eng", "", "English"),
    ("eo", "epo", "", "Esperanto"),
    ("es", "spa", "", "Spanish"),
    ("et", "est", "", "Estonian"),
    ("eu", "eus", "baq", "Basque"),
    ("fa", "fas", "per", "Persian"),
    ("fi", "fin", "", "Finnish"),
    ("fr", "fra", "fre", "French"),
    ("ga", "gle", "", "Irish"),
    ("gl", "glg", "", "Galician"),
    ("he", "heb", "", "Hebrew"),
    ("hi", "hin", "", "Hindi"),
    ("hr", "hrv", "", "Croatian"),
    ("hu", "hun", "", "Hungarian"),
    ("hy", "hye", "arm", "Armenian"),
    ("id", "ind", "", "Indonesian"),
    ("is", "isl", "ice", "Icelandic"),
    ("it", "ita", "", "Italian"),
    ("ja", "jpn", "", "Japanese"),
    ("ka", "kat", "geo", "Georgian"),
    ("kk", "kaz", "", "Kazakh"),
    ("km", "khm", "", "Khmer"),
    ("kn", "kan", "", "Kannada"),
    ("ko", "kor", "", "Korean"),
    ("ku", "kur", "", "Kurdish"),
    ("ky", "kir", "", "Kyrgyz"),
    ("la", "lat", "", "Latin"),
    ("lt", "lit", "", "Lithuanian"),
    ("lv", "lav", "", "Latvian"),
    ("mk", "mkd", "mac", "Macedonian"),
    ("ml", "mal", "", "Malayalam"),
    ("mn", "mon", "", "Mongolian"),
    ("mr", "mar", "", "Marathi"),
    ("ms", "msa", "may", "Malay"),
    ("my", "mya", "bur", "Burmese"),
    ("nb", "nob", "", "Norwegian Bokmal"),
    ("ne", "nep", "", "Nepali"),
    ("nl", "nld", "dut", "Dutch"),
    ("nn", "nno", "", "Norwegian Nynorsk"),
    ("no", "nor", "", "Norwegian"),
    ("pa", "pan", "", "Punjabi"),
    ("pl", "pol", "", "Polish"),
    ("pt", "por", "", "Portuguese"),
    ("ro", "ron", "rum", "Romanian"),
    ("ru", "rus", "", "Russian"),
    ("si", "sin", "", "Sinhala"),
    ("sk", "slk", "slo", "Slovak"),
    ("sl", "slv", "", "Slovenian"),
    ("sq", "sqi", "alb", "Albanian"),
    ("sr", "srp", "scc", "Serbian"),
    ("sv", "swe", "", "Swedish"),
    ("sw", "swa", "", "Swahili"),
    ("ta", "tam", "", "Tamil"),
    ("te", "tel", "", "Telugu"),
    ("tg", "tgk", "", "Tajik"),
    ("th", "tha", "", "Thai"),
    ("tk", "tuk", "", "Turkmen"),
    ("tl", "tgl", "", "Tagalog"),
    ("tr", "tur", "", "Turkish"),
    ("uk", "ukr", "", "Ukrainian"),
    ("ur", "urd", "", "Urdu"),
    ("uz", "uzb", "", "Uzbek"),
    ("vi", "vie", "", "Vietnamese"),
    ("zh", "zho", "chi", "Chinese"),
    ("zu", "zul", "", "Zulu"),
];

type Language = &'static (&'static str, &'static str, &'static str, &'static str);

fn known(name: &str) -> Option<Language> {
    let name = name.to_lowercase();
    let is_it = |language: &Language| {
        let (short, long, older, word) = **language;
        name == short || name == long || !older.is_empty() && name == older || name == word.to_lowercase()
    };
    LANGUAGES.iter().find(is_it).filter(|_| !name.is_empty())
}

/// The language and, behind a line, the country or the script.
fn parts(name: &str) -> (&str, Option<&str>) {
    let (language, rest) = name.split_once(['-', '_']).map_or((name, None), |(language, rest)| (language, Some(rest)));
    let is_part = |rest: &&str| matches!(rest.len(), 2 | 4) && rest.bytes().all(|sign| sign.is_ascii_alphabetic());
    (language, rest.filter(is_part))
}

/// As players look for it in the names of files: `tr`, `pt-BR`. None for what says that nobody knows.
pub fn short(name: &str) -> Option<String> {
    let (language, rest) = parts(name.trim());
    let short = match known(language) {
        Some((short, ..)) => (*short).to_owned(),
        None if language.len() == 3 && language.bytes().all(|sign| sign.is_ascii_alphabetic()) => language.to_lowercase(),
        None => return None,
    };
    let is_none = ["und", "mis", "mul", "zxx", "unk"].contains(&short.as_str());
    (!is_none).then(|| rest.map_or_else(|| short.clone(), |rest| format!("{short}-{rest}")))
}

/// As videos tell it: `tur`.
pub fn long(short: &str) -> String {
    let language = parts(short).0;
    known(language).map_or_else(|| language.to_owned(), |(_, long, ..)| (*long).to_owned())
}

/// The English word.
pub fn word(name: &str) -> String {
    known(parts(name).0).map_or_else(|| name.to_owned(), |(.., word)| (*word).to_owned())
}

/// What subtitles are, as the name of their file or the track tells.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub language: Option<String>,
    /// Only for the few words in another language than that of the film.
    pub is_forced: bool,
    /// With the sounds too.
    pub is_for_deaf: bool,
    /// What the makers say about the film.
    pub is_comment: bool,
}

impl Marks {
    /// What stands between the name of the film and the ending.
    pub fn told(&self) -> String {
        let mut told = String::new();
        let language = self.language.as_deref();
        let marks = [(self.is_forced, "forced"), (self.is_for_deaf, "sdh"), (self.is_comment, "commentary")];
        for mark in language.into_iter().chain(marks.into_iter().filter_map(|(is_so, mark)| is_so.then_some(mark))) {
            told += &format!(".{mark}");
        }
        told
    }

    /// Reads the name of a file that belongs to a video.
    pub fn of(file: &Path, video: &Path) -> Self {
        let stem = |path: &Path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let (name, film) = (stem(file), stem(video));
        let after = name.get(..film.len()).filter(|begin| begin.eq_ignore_ascii_case(&film)).map(|_| &name[film.len()..]);
        // Of another name only the last word counts, and only as programs write it: `Let.It.Be` is not Belarusian.
        let words: Vec<_> = match after {
            Some(after) => after.split(['.', ' ', '(', ')', '[', ']', ',']).collect(),
            None => {
                let mut last: Vec<_> = name.rsplit(['.', ' ', '_', '(', ')', '[', ']']).filter(|word| !word.is_empty()).collect();
                last.pop();
                let are_marks = last.iter().take_while(|word| Self::is_mark(word)).count();
                last.truncate(are_marks + 1);
                last.retain(|word| Self::is_mark(word) || *word == word.to_lowercase() || word.len() > 3);
                last.reverse();
                last
            }
        };
        let mut marks = Self::default();
        for word in words {
            let word = word.trim_matches(['-', '_']);
            match word.to_lowercase().as_str() {
                "forced" | "foreign" => marks.is_forced = true,
                "sdh" | "cc" => marks.is_for_deaf = true,
                // Behind a language it is «hearing impaired», and alone it is Hindi.
                "hi" if marks.language.is_some() => marks.is_for_deaf = true,
                "commentary" => marks.is_comment = true,
                _ if known(parts(word).0).is_some() => marks.language = short(word),
                _ => {}
            }
        }
        marks
    }

    fn is_mark(word: &str) -> bool {
        ["forced", "foreign", "sdh", "cc", "hi", "commentary"].contains(&word.to_lowercase().as_str())
    }
}

/// Short words that every talk in a language has.
const COMMON: [(&str, &str); 19] = [
    ("en", "the you to is it that what of and in this not have for are was me your we"),
    ("tr", "bir bu ne ve için ben sen mi mı var yok çok değil evet hayır şey bana seni daha ama"),
    ("de", "ich nicht das ist sie du wir und es ein was die der mir wie auf mit zu ja"),
    ("fr", "je vous est pas le la que et tu les un une ce il ça qui pour des nous"),
    ("es", "que no de la el es en lo un por qué me una te los se con para está"),
    ("pt", "que não de um uma eu você é com para ele isso os foi está muito bem ela aqui"),
    ("it", "che non di è il un la per sono ho mi ti una lo cosa con questo ma hai"),
    ("nl", "ik je het de een niet dat is wat we van en hij te zijn maar op voor er"),
    ("sv", "jag det är du inte att en och har vi på för med den vad som han ett kan"),
    ("da", "jeg det er du ikke at en og har vi på for med den hvad af han et kan"),
    ("no", "jeg det er du ikke å en og har vi på for med den hva av han et kan"),
    ("fi", "on ei se ja hän minä että mitä olen niin sinä ole tämä nyt mutta kun mitään hyvä olet"),
    ("pl", "nie to się jest na co że w do tak jak mnie za ale czy jestem tego mam już"),
    ("cs", "je to se na že ne co jsem jsi ale tak jak pro by mi tady jste už bych"),
    ("hu", "a nem az hogy és egy is meg van ez de csak mi én ha igen azt jól itt"),
    ("ro", "nu să este ce și în un pe mai că la cu o de asta sunt am bine dar"),
    ("id", "yang aku tidak kau ini itu dan di kita apa ada akan untuk dia kamu dengan bisa saya dari"),
    ("hr", "je da ne se to u i na sam što si za ti me nije kako bi su ali"),
    ("vi", "không tôi anh là có và cô được một này đi của cho ta đã đó với người em"),
];

/// The language that a text is in, if its letters or its words leave little doubt.
pub fn guessed(text: &str) -> Option<&'static str> {
    if text.chars().filter(|sign| sign.is_alphabetic()).count() < 20 {
        return None;
    }
    of_script(text).unwrap_or_else(|| of_words(text, 5).or_else(|| of_letters(text, 5)))
}

/// The language that a text is most likely in, where some language has to be taken.
pub fn likely(text: &str) -> Option<&'static str> {
    guessed(text).or_else(|| of_script(text).flatten()).or_else(|| of_letters(text, 1)).or_else(|| of_words(text, 1))
}

/// Of a script that one language has, or a few that differ in some letters.
fn of_script(text: &str) -> Option<Option<&'static str>> {
    type Test = fn(char) -> bool;
    let count = |test: Test| text.chars().filter(|&sign| test(sign)).count();
    let all = count(char::is_alphabetic);
    let has = |test: Test| count(test) * 3 > all;
    let any = |signs: &str| text.contains(|sign: char| signs.contains(sign));
    if all == 0 {
        return None;
    }
    if has(|sign| matches!(sign, '\u{3040}'..='\u{30FF}')) {
        return Some(Some("ja"));
    }
    let scripts: [(Test, &str); 5] = [
        (|sign| matches!(sign, '\u{AC00}'..='\u{D7A3}'), "ko"),
        (|sign| matches!(sign, '\u{370}'..='\u{3FF}'), "el"),
        (|sign| matches!(sign, '\u{590}'..='\u{5FF}'), "he"),
        (|sign| matches!(sign, '\u{E00}'..='\u{E7F}'), "th"),
        (|sign| matches!(sign, '\u{3400}'..='\u{9FFF}'), "zh"),
    ];
    if let Some((_, language)) = scripts.into_iter().find(|(test, _)| has(*test)) {
        return Some(Some(language));
    }
    if has(|sign| matches!(sign, '\u{600}'..='\u{6FF}')) {
        return Some(Some(if any("پچگی") { "fa" } else { "ar" }));
    }
    if has(|sign| matches!(sign, '\u{400}'..='\u{4FF}')) {
        return Some(match () {
            () if any("іїєґ") => Some("uk"),
            () if any("ыэё") => Some("ru"),
            () if any("ћђјљњ") => Some("sr"),
            () if any("ъ") => Some("bg"),
            () => None,
        });
    }
    None
}

fn of_words(text: &str, fewest: usize) -> Option<&'static str> {
    let words: Vec<_> =
        text.split(|sign: char| !sign.is_alphabetic()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect();
    let known = |common: &str| words.iter().filter(|word| common.split(' ').any(|common| common == *word)).count();
    let mut counts = COMMON.map(|(language, common)| (known(common), language));
    counts.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    let [(most, language), (next, _), ..] = counts;
    (most >= fewest && most * 10 > words.len() && most * 4 > next * 5).then_some(language)
}

/// Short texts have few common words, but letters that hardly another language has.
fn of_letters(text: &str, fewest: usize) -> Option<&'static str> {
    const OWN: [(&str, &str); 6] = [("tr", "ğıİ"), ("pl", "łżśź"), ("cs", "řůě"), ("hu", "őű"), ("ro", "țăţ"), ("vi", "ơưạảấầ")];
    let own = OWN.map(|(language, letters)| (text.chars().filter(|&sign| letters.contains(sign)).count(), language));
    let (most, language) = own.into_iter().max()?;
    let others: usize = own.iter().map(|(count, _)| count).sum::<usize>() - most;
    (most >= fewest && others * 5 < most && !text.contains(['ə', 'Ə'])).then_some(language)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_words_are_enough_where_one_language_has_to_be_taken() {
        for (text, language) in [
            ("Bugün hava çok güzel ve güneşli, herkes dışarıda.", Some("tr")),
            ("Merhaba, nasılsın?", Some("tr")),
            ("The ships came home.", Some("en")),
            ("Das Schiff ist nicht hier.", Some("de")),
            ("Привет, мы здесь", Some("ru")),
            ("Мы рады, это вы", Some("ru")),
            ("12, 13", None),
        ] {
            assert_eq!(likely(text), language, "{text}");
        }
        assert_eq!(guessed("The ships came home."), None);
    }

    #[test]
    fn languages_are_known_by_every_name() {
        for (name, told) in [
            ("tur", Some("tr")),
            ("ger", Some("de")),
            ("deu", Some("de")),
            ("pt-BR", Some("pt-BR")),
            ("zh-Hant", Some("zh-Hant")),
            ("Turkish", Some("tr")),
            ("fil", Some("fil")),
            ("und", None),
            ("", None),
            ("x", None),
        ] {
            assert_eq!(short(name).as_deref(), told, "{name}");
        }
        assert_eq!([long("tr"), long("pt-BR"), long("fil")], ["tur", "por", "fil"]);
        assert_eq!(word("chi"), "Chinese");
    }

    #[test]
    fn names_of_files_tell_the_language() {
        let marks = |file: &str| Marks::of(Path::new(file), Path::new("d/Film.2020.mkv")).told();
        for (file, told) in [
            ("Film.2020.tr.srt", ".tr"),
            ("film.2020.eng.forced.srt", ".en.forced"),
            ("Film.2020.en.hi.srt", ".en.sdh"),
            ("Film.2020.hi.srt", ".hi"),
            ("Film.2020.srt", ""),
            ("Film.2020 (Turkish).srt", ".tr"),
            ("other.pt-BR.srt", ".pt-BR"),
            ("other_tr.srt", ".tr"),
            ("other.en.sdh.srt", ".en.sdh"),
            ("Let.It.Be.srt", ""),
            ("tr.srt", ""),
            ("Some Film Turkish.srt", ".tr"),
        ] {
            assert_eq!(marks(file), told, "{file}");
        }
    }

    #[test]
    fn a_talk_tells_its_language() {
        for (text, language) in [
            ("Ne yapıyorsun? Bu ne? Ben bir şey yapmadım. Sen var ya, çok iyisin ama...", Some("tr")),
            ("What is it that you want? The key is in the box and you have it.", Some("en")),
            ("Где ты был? Мы тебя искали весь вечер.", Some("ru")),
            ("Je ne sais pas ce que vous dites. Tu es là et il est ici.", Some("fr")),
            ("你在哪里？我不知道你在说什么，我们一直在找你，快回来吧。", Some("zh")),
            ("La la la", None),
        ] {
            assert_eq!(guessed(text), language, "{text}");
        }
    }
}
