//! Code-blocks of a JPEG 2000 picture: the arithmetic decoder and the three passes over each bit plane (ITU-T T.800, annexes C and D).

/// How a block was coded, the bits of the style byte.
pub const BYPASS: u8 = 1;
const RESET: u8 = 2;
pub const END_EACH_PASS: u8 = 4;
const CAUSAL: u8 = 8;
const MARKS: u8 = 32;

/// Which direction a band holds the fine detail of.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// None at all, or down.
    Low,
    Across,
    Both,
}

/// Probability of the rarer symbol, the state after the likelier one, after the rarer one, and whether they change places then.
pub const STATES: [(u16, u8, u8, bool); 47] = [
    (0x5601, 1, 1, true),
    (0x3401, 2, 6, false),
    (0x1801, 3, 9, false),
    (0x0AC1, 4, 12, false),
    (0x0521, 5, 29, false),
    (0x0221, 38, 33, false),
    (0x5601, 7, 6, true),
    (0x5401, 8, 14, false),
    (0x4801, 9, 14, false),
    (0x3801, 10, 14, false),
    (0x3001, 11, 17, false),
    (0x2401, 12, 18, false),
    (0x1C01, 13, 20, false),
    (0x1601, 29, 21, false),
    (0x5601, 15, 14, true),
    (0x5401, 16, 14, false),
    (0x5101, 17, 15, false),
    (0x4801, 18, 16, false),
    (0x3801, 19, 17, false),
    (0x3401, 20, 18, false),
    (0x3001, 21, 19, false),
    (0x2801, 22, 19, false),
    (0x2401, 23, 20, false),
    (0x2201, 24, 21, false),
    (0x1C01, 25, 22, false),
    (0x1801, 26, 23, false),
    (0x1601, 27, 24, false),
    (0x1401, 28, 25, false),
    (0x1201, 29, 26, false),
    (0x1101, 30, 27, false),
    (0x0AC1, 31, 28, false),
    (0x09C1, 32, 29, false),
    (0x08A1, 33, 30, false),
    (0x0521, 34, 31, false),
    (0x0441, 35, 32, false),
    (0x02A1, 36, 33, false),
    (0x0221, 37, 34, false),
    (0x0141, 38, 35, false),
    (0x0111, 39, 36, false),
    (0x0085, 40, 37, false),
    (0x0049, 41, 38, false),
    (0x0025, 42, 39, false),
    (0x0015, 43, 40, false),
    (0x0009, 44, 41, false),
    (0x0005, 45, 42, false),
    (0x0001, 45, 43, false),
    (0x5601, 46, 46, false),
];

/// What is known of the bits that follow one pattern.
#[derive(Clone, Copy, Default)]
pub struct Context {
    pub state: u8,
    pub likely: bool,
}

/// Contexts: 0 to 8 for significance, 9 to 13 for signs, 14 to 16 for refinement.
const SIGN: usize = 9;
const REFINE: usize = 14;
const RUN: usize = 17;
const EVEN: usize = 18;

fn fresh_contexts() -> [Context; 19] {
    let mut contexts = [Context::default(); 19];
    contexts[0].state = 4;
    contexts[RUN].state = 3;
    contexts[EVEN].state = 46;
    contexts
}

/// The arithmetic decoder. Data that has ended goes on as ones.
pub struct Arithmetic<'a> {
    data: &'a [u8],
    at: usize,
    code: u32,
    range: u32,
    left: u32,
    /// How often it took more where nothing was left.
    beyond: u32,
}

impl<'a> Arithmetic<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut this = Self { data, at: 0, code: 0, range: 0x8000, left: 0, beyond: 0 };
        this.code = u32::from(this.byte(0)) << 16;
        this.fill();
        this.code <<= 7;
        this.left -= 7;
        this
    }

    fn byte(&self, ahead: usize) -> u8 {
        self.data.get(self.at + ahead).copied().unwrap_or(0xFF)
    }

    fn fill(&mut self) {
        let next = u32::from(self.byte(1));
        if self.byte(0) != 0xFF {
            self.at += 1;
            self.code += next << 8;
            self.left = 8;
        } else if next > 0x8F {
            self.code += 0xFF00;
            self.left = 8;
            self.beyond += 1;
        } else {
            self.at += 1;
            self.code += next << 9;
            self.left = 7;
        }
    }

    /// Whether the data ended so long ago that nothing true comes any more.
    pub fn is_spent(&self) -> bool {
        const AHEAD: u32 = 16;
        self.beyond > AHEAD
    }

    pub fn bit(&mut self, context: &mut Context) -> bool {
        let (rare, after_likely, after_rare, changes) = STATES[usize::from(context.state)];
        let rare = u32::from(rare);
        self.range -= rare;
        let is_low = self.code >> 16 < rare;
        if !is_low {
            self.code -= rare << 16;
            if self.range & 0x8000 != 0 {
                return context.likely;
            }
        }
        // The two parts change places when the rarer one has become the larger.
        let is_likely = is_low == (self.range < rare);
        if is_low {
            self.range = rare;
        }
        let bit = context.likely == is_likely;
        if is_likely {
            context.state = after_likely;
        } else {
            context.likely ^= changes;
            context.state = after_rare;
        }
        while self.range & 0x8000 == 0 {
            if self.left == 0 {
                self.fill();
            }
            self.range <<= 1;
            self.code <<= 1;
            self.left -= 1;
        }
        bit
    }
}

/// Bits that were stored as they are.
struct Plain<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u32,
}

impl Plain<'_> {
    fn bit(&mut self) -> bool {
        if self.left == 0 {
            // A byte after 0xFF starts with an empty bit.
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.byte = self.data.get(self.at).copied().unwrap_or(0xFF);
            self.at += 1;
        }
        self.left -= 1;
        self.byte >> self.left & 1 == 1
    }
}

enum Source<'a> {
    Coded(Arithmetic<'a>),
    Plain(Plain<'a>),
}

/// What is known about a coefficient: which neighbours are not zero, the signs of the four nearest, and its own state.
mod flag {
    pub const UP: u16 = 1;
    pub const DOWN: u16 = 2;
    pub const LEFT: u16 = 4;
    pub const RIGHT: u16 = 8;
    pub const UP_LEFT: u16 = 16;
    pub const UP_RIGHT: u16 = 32;
    pub const DOWN_LEFT: u16 = 64;
    pub const DOWN_RIGHT: u16 = 128;
    pub const AROUND: u16 = 255;
    /// Shift from a neighbour to its sign.
    pub const SIGNS: u32 = 8;
    pub const FOUND: u16 = 1 << 12;
    pub const SEEN: u16 = 1 << 13;
    pub const REFINED: u16 = 1 << 14;
}

/// One run of passes whose data stands by itself.
pub struct Segment {
    pub passes: usize,
    pub data: Vec<u8>,
}

pub struct Block {
    width: usize,
    height: usize,
    style: u8,
    detail: Detail,
    /// With a border of one on all sides.
    flags: Vec<u16>,
    /// Sizes with one bit below the point, which holds the middle of what is not known.
    sizes: Vec<u32>,
    is_negative: Vec<bool>,
    contexts: [Context; 19],
}

impl Block {
    /// The coefficients of a block in rows, each with one bit below the point. `planes` counts the bit planes that hold anything.
    pub fn decode(size: (usize, usize), planes: u32, detail: Detail, style: u8, segments: &[Segment]) -> Vec<i32> {
        let (width, height) = size;
        let mut block = Block {
            width,
            height,
            style,
            detail,
            flags: vec![0; (width + 2) * (height + 2)],
            sizes: vec![0; width * height],
            is_negative: vec![false; width * height],
            contexts: fresh_contexts(),
        };
        let mut pass = 0;
        'all: for segment in segments {
            // The first pass over the data is a clean-up, the plane after the fourth may be stored plainly.
            let is_plain = style & BYPASS != 0 && pass >= 10 && pass % 3 != 0;
            let mut source = if is_plain {
                Source::Plain(Plain { data: &segment.data, at: 0, byte: 0, left: 0 })
            } else {
                Source::Coded(Arithmetic::new(&segment.data))
            };
            if segment.data.is_empty() {
                break;
            }
            for _ in 0..segment.passes {
                let plane = (pass as u32).div_ceil(3);
                if plane >= planes {
                    break 'all;
                }
                let one = 1 << (planes - plane);
                match pass % 3 {
                    1 => block.find(&mut source, one),
                    2 => block.refine(&mut source, one),
                    _ => block.clean_up(&mut source, one),
                }
                if style & RESET != 0 {
                    block.contexts = fresh_contexts();
                }
                pass += 1;
            }
        }
        let signed = |(size, is_negative): (&u32, &bool)| if *is_negative { -(*size as i32) } else { *size as i32 };
        block.sizes.iter().zip(&block.is_negative).map(signed).collect()
    }

    /// Where the flags of a coefficient lie.
    fn flag_at(&self, x: usize, y: usize) -> usize {
        (y + 1) * (self.width + 2) + x + 1
    }

    /// The flags as the coder saw them: some blocks do not look into the next four rows.
    fn seen_flags(&self, x: usize, y: usize) -> u16 {
        let flags = self.flags[self.flag_at(x, y)];
        if self.style & CAUSAL != 0 && y % 4 == 3 {
            flags & !(flag::DOWN | flag::DOWN_LEFT | flag::DOWN_RIGHT | flag::DOWN << flag::SIGNS)
        } else {
            flags
        }
    }

    /// Calls back for every coefficient in the order of the passes: four rows at a time, down each column.
    fn each(&mut self, mut visit: impl FnMut(&mut Self, usize, usize)) {
        for top in (0..self.height).step_by(4) {
            for x in 0..self.width {
                for y in top..(top + 4).min(self.height) {
                    visit(self, x, y);
                }
            }
        }
    }

    fn find(&mut self, source: &mut Source, one: u32) {
        self.each(|block, x, y| {
            let flags = block.seen_flags(x, y);
            if flags & flag::FOUND != 0 || flags & flag::AROUND == 0 {
                return;
            }
            let is_found = match source {
                Source::Coded(coded) => coded.bit(&mut block.contexts[around(flags, block.detail)]),
                Source::Plain(plain) => plain.bit(),
            };
            if is_found {
                block.take_sign(source, x, y, one);
            }
            let at = block.flag_at(x, y);
            block.flags[at] |= flag::SEEN;
        });
    }

    fn refine(&mut self, source: &mut Source, one: u32) {
        self.each(|block, x, y| {
            let flags = block.seen_flags(x, y);
            if flags & (flag::FOUND | flag::SEEN) != flag::FOUND {
                return;
            }
            let context = match flags {
                _ if flags & flag::REFINED != 0 => REFINE + 2,
                _ if flags & flag::AROUND != 0 => REFINE + 1,
                _ => REFINE,
            };
            let is_upper = match source {
                Source::Coded(coded) => coded.bit(&mut block.contexts[context]),
                Source::Plain(plain) => plain.bit(),
            };
            let size = &mut block.sizes[y * block.width + x];
            *size = if is_upper { *size + one / 2 } else { *size - one / 2 };
            let at = block.flag_at(x, y);
            block.flags[at] |= flag::REFINED;
        });
    }

    fn clean_up(&mut self, source: &mut Source, one: u32) {
        let Source::Coded(coded) = source else { return };
        for top in (0..self.height).step_by(4) {
            for x in 0..self.width {
                let mut y = top;
                let mut is_known = false;
                let is_quiet = |y| self.seen_flags(x, y) & (flag::AROUND | flag::FOUND | flag::SEEN) == 0;
                if top + 4 <= self.height && (top..top + 4).all(is_quiet) {
                    if !coded.bit(&mut self.contexts[RUN]) {
                        continue;
                    }
                    let upper = coded.bit(&mut self.contexts[EVEN]);
                    let lower = coded.bit(&mut self.contexts[EVEN]);
                    y += usize::from(upper) * 2 + usize::from(lower);
                    is_known = true;
                }
                for y in y..(top + 4).min(self.height) {
                    let flags = self.seen_flags(x, y);
                    if flags & (flag::FOUND | flag::SEEN) == 0 {
                        let is_found = is_known || coded.bit(&mut self.contexts[around(flags, self.detail)]);
                        if is_found {
                            let is_negative = self.coded_sign(coded, x, y);
                            self.set(x, y, one, is_negative);
                        }
                    }
                    is_known = false;
                }
            }
        }
        self.flags.iter_mut().for_each(|flags| *flags &= !flag::SEEN);
        if self.style & MARKS != 0 {
            (0..4).for_each(|_| _ = coded.bit(&mut self.contexts[EVEN]));
        }
    }

    fn take_sign(&mut self, source: &mut Source, x: usize, y: usize, one: u32) {
        let is_negative = match source {
            Source::Coded(coded) => self.coded_sign(coded, x, y),
            Source::Plain(plain) => plain.bit(),
        };
        self.set(x, y, one, is_negative);
    }

    fn coded_sign(&mut self, coded: &mut Arithmetic, x: usize, y: usize) -> bool {
        let flags = self.seen_flags(x, y);
        let side = |way: u16| match (flags & way != 0, flags >> flag::SIGNS & way != 0) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => -1,
        };
        let across = (side(flag::LEFT) + side(flag::RIGHT)).clamp(-1, 1);
        let down = (side(flag::UP) + side(flag::DOWN)).clamp(-1, 1);
        let is_turned = across < 0 || (across == 0 && down < 0);
        let context = match if is_turned { (-across, -down) } else { (across, down) } {
            (0, 0) => 0,
            (0, _) => 1,
            (_, -1) => 2,
            (_, 0) => 3,
            _ => 4,
        };
        coded.bit(&mut self.contexts[SIGN + context]) != is_turned
    }

    fn set(&mut self, x: usize, y: usize, one: u32, is_negative: bool) {
        self.sizes[y * self.width + x] = one | (one / 2);
        self.is_negative[y * self.width + x] = is_negative;
        let row = self.width + 2;
        let at = self.flag_at(x, y);
        self.flags[at] |= flag::FOUND;
        let near = |way: u16| if is_negative { way | way << flag::SIGNS } else { way };
        self.flags[at - row] |= near(flag::DOWN);
        self.flags[at + row] |= near(flag::UP);
        self.flags[at - 1] |= near(flag::RIGHT);
        self.flags[at + 1] |= near(flag::LEFT);
        self.flags[at - row - 1] |= flag::DOWN_RIGHT;
        self.flags[at - row + 1] |= flag::DOWN_LEFT;
        self.flags[at + row - 1] |= flag::UP_RIGHT;
        self.flags[at + row + 1] |= flag::UP_LEFT;
    }
}

/// The context for whether a coefficient is found, from its neighbours.
fn around(flags: u16, detail: Detail) -> usize {
    let across = (flags & (flag::LEFT | flag::RIGHT)).count_ones();
    let down = (flags & (flag::UP | flag::DOWN)).count_ones();
    let corners = (flags & (flag::UP_LEFT | flag::UP_RIGHT | flag::DOWN_LEFT | flag::DOWN_RIGHT)).count_ones();
    let (first, second) = if detail == Detail::Across { (down, across) } else { (across, down) };
    if detail == Detail::Both {
        return match (corners, across + down) {
            (0, sides) => sides.min(2) as usize,
            (1, sides) => 3 + sides.min(2) as usize,
            (2, 0) => 6,
            (2, _) => 7,
            _ => 8,
        };
    }
    match (first, second, corners) {
        (2, ..) => 8,
        (1, 1.., _) => 7,
        (1, 0, 1..) => 6,
        (1, 0, 0) => 5,
        (_, 2, _) => 4,
        (_, 1, _) => 3,
        _ => corners.min(2) as usize,
    }
}
