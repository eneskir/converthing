//! Markdown, read as CommonMark and GitHub have it, and written so that both show the same.

mod blocks;
mod line;
mod write;

use std::collections::HashMap;
use std::rc::Rc;

pub use blocks::may_have_table;
pub use write::{barred, piped, write};

use super::page::{self, Finder, Sheet};
use super::{Block, Document, Piece, Style, What, plain};
use crate::data::{self, Data};
use crate::html;
use crate::kind::Kind;

const SETTINGS: &str = "the settings above the text are not in it";

#[derive(Clone, Copy)]
pub struct Manner {
    /// As the standard has it to the letter. Else signs beside letters of East Asia mean what they were meant to.
    is_strict: bool,
    /// Whether addresses without any signs around them are links.
    has_bare_links: bool,
}

pub fn read(text: &str, find: Finder) -> Document {
    let mut document = Document::default();
    let text = settings(text, &mut document).unwrap_or(text);
    let html = blocks::read(text, Manner { is_strict: false, has_bare_links: true });
    let mut document = page::add(document, &html::read(&html, false), Sheet::default(), find, &|name| name.into());
    let slugs = slugs(&document.blocks);
    // A capital İ becomes two signs in the name that GitHub makes, and nobody writes the second one.
    let bare = |name: &str| super::picture::without_percent(name).to_lowercase().replace('\u{307}', "");
    let known: HashMap<String, Rc<str>> = slugs.iter().rev().map(|(_, slug)| (bare(slug), slug.as_str().into())).collect();
    let mut left = slugs.iter();
    super::each_mut(&mut document.blocks, &mut |block| {
        if let Block::Heading { words, .. } = block
            && let Some((_, slug)) = left.next()
        {
            words.insert(0, Piece { what: What::Name(slug.as_str().into()), style: Style::default(), link: None });
        }
    });
    document.change_words(&mut |words| {
        for link in words.iter_mut().filter_map(|piece| piece.link.as_mut()) {
            if let Some(slug) = link.strip_prefix('#').and_then(|name| known.get(&bare(name))) {
                *link = format!("#{slug}").into();
            }
        }
    });
    document.settle();
    document
}

/// What some programs keep above the text, between two lines of dashes; gives the text below it.
fn settings<'a>(text: &'a str, document: &mut Document) -> Option<&'a str> {
    let inner = text.strip_prefix("---\n")?;
    let end = inner.find("\n---\n").or_else(|| inner.strip_suffix("\n---").map(str::len))?;
    let Ok(data::Tree { data: Data::Map(map), .. }) = data::read(&inner.as_bytes()[..end], Kind::Yaml) else { return None };
    for (name, value) in map {
        let told = if let Data::Text(text) = &value { text } else { "" };
        match &*name {
            "title" if !told.is_empty() => told.clone_into(&mut document.title),
            "author" if !told.is_empty() => told.clone_into(&mut document.author),
            "lang" | "language" if !told.is_empty() => told.clone_into(&mut document.language),
            _ => document.lose(SETTINGS),
        }
    }
    Some(inner.get(end + 5..).unwrap_or_default())
}

/// The names that GitHub gives to headings, so that links lead to them, beside the names that each has here.
fn slugs(blocks: &[Block]) -> Vec<(Vec<Rc<str>>, String)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut all = Vec::new();
    super::each(blocks, &mut |block| {
        let Block::Heading { words, .. } = block else { return };
        let kept =
            |sign: &char| sign.is_alphanumeric() || [' ', '-', '_'].contains(sign) || matches!(sign, '\u{300}'..='\u{36F}');
        let slug = plain(words).trim().to_lowercase().chars().filter(kept).collect::<String>().replace(' ', "-");
        let count = counts.entry(slug.clone()).or_insert(0);
        let own = if *count == 0 { slug } else { format!("{slug}-{count}") };
        *count += 1;
        let name = |piece: &Piece| if let What::Name(name) = &piece.what { Some(name.clone()) } else { None };
        all.push((words.iter().filter_map(name).collect(), own));
    });
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRICT: Manner = Manner { is_strict: true, has_bare_links: true };

    fn html(text: &str) -> String {
        let html = blocks::read(text, STRICT).replace(" style=\"white-space: pre\"", "");
        html.replace(">\n<", "><").replace("\n</li>", "</li>").trim_end().to_owned()
    }

    /// Examples out of the standard of CommonMark and that of GitHub.
    #[test]
    fn signs_mean_what_the_standard_says() {
        for (text, wanted) in [
            ("\tfoo\tbaz\t\tbim", "<pre><code>foo\tbaz\t\tbim\n</code></pre>"),
            ("  - foo\n\n\tbar", "<ul><li><p>foo</p><p>bar</p></li></ul>"),
            ("- foo\n\n\t\tbar", "<ul><li><p>foo</p><pre><code>  bar\n</code></pre></li></ul>"),
            (">\t\tfoo", "<blockquote><pre><code>  foo\n</code></pre></blockquote>"),
            ("- `one\n- two`", "<ul><li>`one</li><li>two`</li></ul>"),
            ("***\n---\n___", "<hr><hr><hr>"),
            ("- foo\n***\n- bar", "<ul><li>foo</li></ul><hr><ul><li>bar</li></ul>"),
            ("Foo\n---\nbar", "<h2>Foo</h2><p>bar</p>"),
            ("- Foo\n- * * *", "<ul><li>Foo</li><li><hr></li></ul>"),
            ("# foo #\n####### foo\n#5 bolt\n## foo ##b", "<h1>foo</h1><p>####### foo\n#5 bolt</p><h2>foo ##b</h2>"),
            ("Foo\nBar\n===", "<h1>Foo\nBar</h1>"),
            ("- a\n - b\n  - c\n   - d\n    - e", "<ul><li>a</li><li>b</li><li>c</li><li>d\n- e</li></ul>"),
            ("    chunk1\n      \n      chunk2", "<pre><code>chunk1\n  \n  chunk2\n</code></pre>"),
            (
                "```\naaa\n  ```\n\n~~~ ruby startline=3\ndef\n~~~~",
                "<pre><code>aaa\n</code></pre><pre><code class=\"language-ruby\">def\n</code></pre>",
            ),
            ("> ```\n> aaa\n\nbbb", "<blockquote><pre><code>aaa\n</code></pre></blockquote><p>bbb</p>"),
            ("<div>\n*foo*\n\n*bar*", "<div>\n*foo*\n<p><em>bar</em></p>"),
            (
                "[foo]: /url \"title\"\n\n[foo] [Foo][] [a][foo]",
                "<p><a href=\"/url\" title=\"title\">foo</a> <a href=\"/url\" title=\"title\">Foo</a> <a href=\"/url\" title=\"title\">a</a></p>",
            ),
            ("[foo]\n\n> [foo]: /url", "<p><a href=\"/url\">foo</a></p><blockquote></blockquote>"),
            ("> # Foo\n> bar\nbaz", "<blockquote><h1>Foo</h1><p>bar\nbaz</p></blockquote>"),
            ("> - foo\n- bar", "<blockquote><ul><li>foo</li></ul></blockquote><ul><li>bar</li></ul>"),
            (
                "1.  A paragraph\n    with two lines.\n\n        indented code\n\n    > A block quote.",
                "<ol start=\"1\"><li><p>A paragraph\nwith two lines.</p><pre><code>indented code\n</code></pre><blockquote><p>A block quote.</p></blockquote></li></ol>",
            ),
            ("- foo\n\n  bar\n- baz", "<ul><li><p>foo</p><p>bar</p></li><li><p>baz</p></li></ul>"),
            ("-\n  foo\n-\n  ```\n  bar\n  ```", "<ul><li>foo</li><li><pre><code>bar\n</code></pre></li></ul>"),
            (
                "The number is\n14.  The number\n\n1. a\n1) b",
                "<p>The number is\n14.  The number</p><ol start=\"1\"><li>a</li></ol><ol start=\"1\"><li>b</li></ol>",
            ),
            ("- a\n  - b\n\n    c\n- d", "<ul><li>a\n<ul><li><p>b</p><p>c</p></li></ul></li><li>d</li></ul>"),
            ("* a\n  > b\n  >\n* c", "<ul><li>a\n<blockquote><p>b</p></blockquote></li><li>c</li></ul>"),
            (r"\*a\* \a \\ &copy; &#35; &nbsp;b &foo;", "<p>*a* \\a \\ © # \u{A0}b &amp;foo;</p>"),
            ("`` foo ` bar `` ` a ` `b", "<p><code>foo ` bar</code> <code>a</code> `b</p>"),
            ("*foo bar* a * foo* a*\"foo\"*", "<p><em>foo bar</em> a * foo* a*&quot;foo&quot;*</p>"),
            ("foo_bar_ _(bar)_ **foo**bar", "<p>foo_bar_ <em>(bar)</em> <strong>foo</strong>bar</p>"),
            (
                "*(**foo**)* **Gomphocarpus (*Gomph*)**",
                "<p><em>(<strong>foo</strong>)</em> <strong>Gomphocarpus (<em>Gomph</em>)</strong></p>",
            ),
            (
                "*foo**bar**baz* ***foo** bar* *foo **bar***",
                "<p><em>foo<strong>bar</strong>baz</em> <em><strong>foo</strong> bar</em> <em>foo <strong>bar</strong></em></p>",
            ),
            (
                "***foo***\n\n**foo*\n\n****foo*\n\n*foo****",
                "<p><em><strong>foo</strong></em></p><p>*<em>foo</em></p><p>***<em>foo</em></p><p><em>foo</em>***</p>",
            ),
            (
                "foo***bar***baz\n\n**foo***\n\n*foo**bar*",
                "<p>foo<em><strong>bar</strong></em>baz</p><p><strong>foo</strong>*</p><p><em>foo**bar</em></p>",
            ),
            ("*foo _bar* baz_ **a `*` b**", "<p><em>foo _bar</em> baz_ <strong>a <code>*</code> b</strong></p>"),
            (
                "[link](/uri \"a\") [l](</my uri>) [l](/my uri) [l](foo(and(bar)))",
                "<p><a href=\"/uri\" title=\"a\">link</a> <a href=\"/my uri\">l</a> [l](/my uri) <a href=\"foo(and(bar))\">l</a></p>",
            ),
            ("[foo [bar](/uri)](/uri) *[foo*](/uri)", "<p>[foo <a href=\"/uri\">bar</a>](/uri) *<a href=\"/uri\">foo*</a></p>"),
            (
                "![foo *bar*](/url \"t\") [![moon](m.jpg)](/uri)",
                "<p><img src=\"/url\" alt=\"foo bar\"> <a href=\"/uri\"><img src=\"m.jpg\" alt=\"moon\"></a></p>",
            ),
            (
                "<http://a.b?c=1&d=2> <A@b.c> <a+b:c> <b2/> < a>",
                "<p><a href=\"http://a.b?c=1&amp;d=2\">http://a.b?c=1&amp;d=2</a> <a href=\"mailto:A@b.c\">A@b.c</a> <a href=\"a+b:c\">a+b:c</a> <b2/> &lt; a&gt;</p>",
            ),
            ("foo  \n  bar\\\nbaz\\", "<p>foo<br>\nbar<br>\nbaz\\</p>"),
            // GitHub's own.
            (
                "| foo | bar |\n| --- | :-: |\n| b `\\|` az | \n| a | b | c |\nx",
                "<table><thead><tr><th>foo</th><th align=\"center\">bar</th></tr></thead><tr><td>b <code>|</code> az</td><td align=\"center\"></td></tr><tr><td>a</td><td align=\"center\">b</td></tr><tr><td>x</td><td align=\"center\"></td></tr></table>",
            ),
            (
                "- [ ] foo\n- [x] bar",
                "<ul><li><input type=\"checkbox\"> foo</li><li><input type=\"checkbox\" checked> bar</li></ul>",
            ),
            ("~~Hi~~ Hello, ~there~ world! ~~~no~~~", "<p><del>Hi</del> Hello, <del>there</del> world! ~~~no~~~</p>"),
            (
                "Visit www.commonmark.org/a.b. (http://a.com/q(x)) foo@ornek.com.",
                "<p>Visit <a href=\"http://www.commonmark.org/a.b\">www.commonmark.org/a.b</a>. (<a href=\"http://a.com/q(x)\">http://a.com/q(x)</a>) <a href=\"mailto:foo@ornek.com\">foo@ornek.com</a>.</p>",
            ),
            (
                "a[^1] b[^x]\n\n[^1]: note\n    more\n\n    last\n\nc",
                "<p>a<a href=\"#note-1\" role=\"doc-noteref\">1</a> b[^x]</p><p>c</p><section class=\"footnotes\"><ol><li id=\"note-1\"><p>note\nmore</p><p>last</p></li></ol></section>",
            ),
        ] {
            assert_eq!(html(text), wanted, "{text}");
        }
    }

    #[test]
    fn east_asian_text_needs_no_room_around_its_signs() {
        let lenient = Manner { is_strict: false, has_bare_links: true };
        assert_eq!(blocks::read("**北京（中国）**是\n首都", lenient).trim(), "<p><strong>北京（中国）</strong>是首都</p>");
    }

    /// The text comes back as it was, and so means the same.
    #[test]
    fn what_is_written_the_usual_way_comes_back_letter_by_letter() {
        for text in [
            "# Işıklı başlık\n\nBir **kalın**, bir *eğik*, bir ~~çizik~~ ve `kod`.\n\n## İkinci *başlık*\n\nSon.\n",
            "- a\n- b\n  - c\n    - d\n- e\n\n1. bir\n\n2. iki\n\n   daha\n\n3. üç\n",
            "- [ ] yap\n- [x] oldu\n",
            "> Alıntı\n>\n> > iç\n\n---\n\n```rust\nfn main() {}\n\n// ``\n```\n",
            "| Ad   | Fiyat | Not  |\n| ---- | ----: | :--: |\n| Elma |  1,50 | a\\|b |\n",
            "[bağ](https://a.b/c?d=1&e=2) <https://a.b> ![resim](a.png) ve snake_case_name 2 * 3 * 4 a < b & c\n",
            "Satır sonu  \nyeni satır. **北京**很大。 *مرحبا* שלום\n",
            "Not[^1] ve bir daha[^2].\n\n[^1]: İlk *not*.\n\n[^2]: İkinci.\n\n    Uzun.\n",
            "[aşağı](#üçüncü-bölüm-ş)\n\n## Üçüncü bölüm: Ş\n",
            "<div align=\"center\">\n\n# Orta\n\n**ortada**\n\n</div>\n\nSolda\n",
            "\\# baş değil\n\n1\\. sıra değil\n\n\\- madde değil\n\n\\*yıldız\\* \\_alt\\_ \\`kod\\` \\<b> \\&amp;\n",
            "- a\n\n* b\n\n- c\n",
        ] {
            let document = read(text, &|_| None);
            let (written, _) = write(&document, &|_| String::new());
            assert_eq!(written, text);
        }
    }

    #[test]
    fn words_in_every_style_are_read_back_as_they_were() {
        let words = [
            "a",
            " b ",
            "c",
            "* ",
            "_",
            "d*",
            "**",
            "[x](y)",
            "`",
            "e`",
            "<b>",
            "&lt;",
            "(",
            ")",
            "\\",
            "|",
            "北京",
            "（中）",
            "~",
            "# ",
            "1. ",
            "www.a.b",
            "!",
        ];
        let mut seed = 7_u32;
        let mut next = |most: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % most
        };
        for _ in 0..3000 {
            let mut line = Vec::new();
            for _ in 0..1 + next(5) {
                let mut piece = Piece::text(words[next(words.len())], Style::default());
                for style in Style::ALL {
                    piece.style.set(style, next(6) == 0);
                }
                piece.link = (next(6) == 0).then(|| ["/a b", "https://a.b/(c", "#x\\y"][next(3)].into());
                line.push(piece);
            }
            let page = [Block::paragraph(line)];
            let document = Document { blocks: page.to_vec(), ..Document::default() };
            let (written, _) = write(&document, &|_| String::new());
            let read = page::read(&blocks::read(&written, Manner { is_strict: true, has_bare_links: false }), &|_| None);
            let shown =
                |blocks: &[Block]| super::super::web::whole(&Document { blocks: blocks.to_vec(), ..Document::default() }, "");
            // What a browser shows of both is the same.
            let wanted = page::read(&shown(&page), &|_| None);
            let is_same = crate::writing::markdown::write::is_same(&read.blocks, &wanted.blocks);
            assert!(is_same, "{written}\n{:?}\n{:?}", read.blocks, wanted.blocks);
        }
    }

    #[test]
    fn hostile_texts_do_no_harm() {
        let many = 20_000;
        for part in ["[", "*a ", "**a _b ", "> ", "- ", "`a``", "<a", "![", "[a](", "[^", "*a*_", "&", "|", "<!--", "\\", "a@"] {
            let text = part.repeat(many);
            read(&text, &|_| None);
        }
        for text in
            ["---\n", "---\n---\n", "---\na: b\n---", "[a]:", "[a]: <", "[a]: b \"", "|\n|-|", "\u{0}", "```", "- ", "[^a]:"]
        {
            read(text, &|_| None);
        }
    }

    #[test]
    fn links_find_their_headings() {
        let document =
            read("[a](#ikinci-bölüm) [b](#%C4%B1%C5%9F%C4%B1k) [c](#none)\n\n# İkinci Bölüm\n\n## Işık\n\n## ışık\n", &|_| None);
        let (text, _) = write(&document, &|_| String::new());
        assert_eq!(text, "[a](#i\u{307}kinci-bölüm) [b](#ışık) c\n\n# İkinci Bölüm\n\n## Işık\n\n## ışık\n");
    }

    #[test]
    fn settings_above_the_text_name_the_document() {
        let document = read("---\ntitle: Işık\nauthor: A\nlang: tr\n---\nx", &|_| None);
        assert_eq!((document.title.as_str(), document.language.as_str(), document.blocks.len()), ("Işık", "tr", 1));
        assert!(document.losses.is_empty());
        assert_eq!(read("---\n\na\n\n---\n", &|_| None).blocks.len(), 3);
    }
}
