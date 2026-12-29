//! How the pages and the letters of a document look, as far as its styles say it.

/// All measures are twentieths of a point, and those of letters half points.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub page: (usize, usize),
    /// From the left, the top, the right and the bottom edge.
    pub margins: [usize; 4],
    pub font: String,
    pub size: usize,
    /// The least from one line to the next. Without it that is a little more than the font asks for.
    pub line: Option<usize>,
    /// What is free behind a paragraph.
    pub after: usize,
    pub heads: [Head; 6],
    /// What runs over the pages and below them.
    pub edges: [Edge; 2],
    /// The number of the first page.
    pub first: usize,
}

/// What stands on every page over the text or below it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edge {
    /// Each line on the left, in the middle and on the right, with [`PAGE`] for the number of the page.
    pub lines: Vec<[String; 3]>,
    /// From the edge of the paper.
    pub far: usize,
    pub size: usize,
    pub is_italic: bool,
    /// Whether the first page has it too.
    pub is_on_first: bool,
}

/// Stands for the number of a page.
pub const PAGE: char = '\u{1}';

/// The look of the headings of one level.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    /// Without one it is that of the text.
    pub font: Option<String>,
    pub size: usize,
    pub before: usize,
    pub is_bold: bool,
    pub is_italic: bool,
    pub colour: Option<[u8; 3]>,
}

impl Default for Setting {
    /// A page of A4.
    fn default() -> Self {
        const HEADS: [(usize, usize); 6] = [(36, 360), (30, 320), (26, 280), (24, 240), (22, 200), (22, 200)];
        let mut level = 0;
        let heads = HEADS.map(|(size, before)| {
            level += 1;
            Head { font: None, size, before, is_bold: true, is_italic: level == 6, colour: None }
        });
        Self {
            page: (11906, 16838),
            margins: [1440; 4],
            font: "Calibri".into(),
            size: 22,
            line: None,
            after: 160,
            heads,
            edges: Default::default(),
            first: 1,
        }
    }
}

impl Setting {
    /// The room between the margins, across and down.
    pub fn room(&self) -> (usize, usize) {
        let [left, top, right, bottom] = self.margins;
        (self.page.0.saturating_sub(left + right).max(1), self.page.1.saturating_sub(top + bottom).max(1))
    }

    /// Whether the first page looks other than the rest.
    pub fn begins_bare(&self) -> bool {
        self.edges.iter().any(|edge| !edge.lines.is_empty() && !edge.is_on_first)
    }

    /// Of notes and code.
    pub fn smaller(&self) -> usize {
        self.size.saturating_sub(2).max(2)
    }
}
