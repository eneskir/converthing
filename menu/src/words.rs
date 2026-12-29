//! The few words of the menu, in the language Windows has for its own.

use windows::Win32::Globalization::GetUserDefaultUILanguage;

pub struct Words {
    pub smaller: &'static str,
    pub traces: &'static str,
    pub open: &'static str,
    /// Before and after the ending.
    pub paste: [&'static str; 2],
    pub paste_text: &'static str,
    /// What a picture and a text are called that were copied and have no name.
    pub picture: &'static str,
    pub text: &'static str,
}

pub fn words() -> Words {
    const LANGUAGE_ALONE: u16 = 0x3ff;
    // SAFETY: it takes nothing and only tells a number.
    let [smaller, traces, open, before, after, paste_text, picture, text] =
        match unsafe { GetUserDefaultUILanguage() } & LANGUAGE_ALONE {
            0x04 => ["压缩到 25 MB 以下", "查看隐藏信息", "在 Converthing 中打开", "粘贴为 ", "", "粘贴为纯文本", "图片", "文本"],
            0x07 => [
                "Auf unter 25 MB verkleinern",
                "Verborgene Angaben ansehen",
                "In Converthing öffnen",
                "Als ",
                " einfügen",
                "Als reinen Text einfügen",
                "Bild",
                "Text",
            ],
            0x0a => [
                "Reducir a menos de 25 MB",
                "Ver información oculta",
                "Abrir en Converthing",
                "Pegar como ",
                "",
                "Pegar como texto sin formato",
                "Imagen",
                "Texto",
            ],
            0x0c => [
                "Réduire à moins de 25 Mo",
                "Voir les infos cachées",
                "Ouvrir dans Converthing",
                "Coller en ",
                "",
                "Coller en texte brut",
                "Image",
                "Texte",
            ],
            0x16 => [
                "Reduzir para menos de 25 MB",
                "Ver informações ocultas",
                "Abrir no Converthing",
                "Colar como ",
                "",
                "Colar como texto sem formatação",
                "Imagem",
                "Texto",
            ],
            0x1f => [
                "25 MB'ın altına indir",
                "Gizli bilgileri incele",
                "Converthing'de aç",
                "",
                " olarak yapıştır",
                "Düz yazı olarak yapıştır",
                "Görsel",
                "Yazı",
            ],
            _ => [
                "Make smaller than 25 MB",
                "View hidden information",
                "Open in Converthing",
                "Paste as ",
                "",
                "Paste as plain text",
                "Picture",
                "Text",
            ],
        };
    Words { smaller, traces, open, paste: [before, after], paste_text, picture, text }
}

/// As the window writes an ending.
pub fn ending(name: &str) -> String {
    if name == "webp" { "WebP".to_owned() } else { name.to_uppercase() }
}
