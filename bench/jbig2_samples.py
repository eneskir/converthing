"""Writes small pictures in every way that JBIG2 (ITU-T T.88) knows, for the tests of the reader."""
import struct

import numpy as np

# Probability of the rarer symbol, the state after the likelier one, after the rarer one, and whether they change places then.
STATES = [
    (0x5601, 1, 1, 1), (0x3401, 2, 6, 0), (0x1801, 3, 9, 0), (0x0AC1, 4, 12, 0), (0x0521, 5, 29, 0), (0x0221, 38, 33, 0),
    (0x5601, 7, 6, 1), (0x5401, 8, 14, 0), (0x4801, 9, 14, 0), (0x3801, 10, 14, 0), (0x3001, 11, 17, 0), (0x2401, 12, 18, 0),
    (0x1C01, 13, 20, 0), (0x1601, 29, 21, 0), (0x5601, 15, 14, 1), (0x5401, 16, 14, 0), (0x5101, 17, 15, 0), (0x4801, 18, 16, 0),
    (0x3801, 19, 17, 0), (0x3401, 20, 18, 0), (0x3001, 21, 19, 0), (0x2801, 22, 19, 0), (0x2401, 23, 20, 0), (0x2201, 24, 21, 0),
    (0x1C01, 25, 22, 0), (0x1801, 26, 23, 0), (0x1601, 27, 24, 0), (0x1401, 28, 25, 0), (0x1201, 29, 26, 0), (0x1101, 30, 27, 0),
    (0x0AC1, 31, 28, 0), (0x09C1, 32, 29, 0), (0x08A1, 33, 30, 0), (0x0521, 34, 31, 0), (0x0441, 35, 32, 0), (0x02A1, 36, 33, 0),
    (0x0221, 37, 34, 0), (0x0141, 38, 35, 0), (0x0111, 39, 36, 0), (0x0085, 40, 37, 0), (0x0049, 41, 38, 0), (0x0025, 42, 39, 0),
    (0x0015, 43, 40, 0), (0x0009, 44, 41, 0), (0x0005, 45, 42, 0), (0x0001, 45, 43, 0), (0x5601, 46, 46, 0),
]
OR, AND, XOR, SAME, REPLACE = range(5)
BOTTOM_LEFT, TOP_LEFT, BOTTOM_RIGHT, TOP_RIGHT = range(4)


class Coder:
    """The arithmetic coder of annex E, with the numbers of annex A."""

    def __init__(self):
        self.out, self.code, self.range, self.left = [0], 0, 0x8000, 12
        self.known = {}

    def put(self, context, bit):
        state, likely = self.known.get(context, (0, 0))
        rare, after_likely, after_rare, changes = STATES[state]
        self.range -= rare
        is_likely = bit == likely
        if is_likely and self.range & 0x8000:
            self.code += rare
            return
        if is_likely == (self.range < rare):
            self.range = rare
        else:
            self.code += rare
        self.known[context] = (after_likely, likely) if is_likely else (after_rare, likely ^ changes)
        while not self.range & 0x8000:
            self.range, self.code, self.left = self.range << 1, self.code << 1, self.left - 1
            if not self.left:
                self.push()

    def push(self):
        if self.code >= 1 << 27 and self.out[-1] != 0xFF:
            self.out[-1] += 1
            self.code -= 1 << 27
        bits = 7 if self.out[-1] == 0xFF else 8
        self.out.append(self.code >> (27 - bits))
        self.code &= (1 << (27 - bits)) - 1
        self.left = bits

    def end(self):
        most = self.code + self.range
        self.code |= 0xFFFF
        if self.code >= most:
            self.code -= 0x8000
        for _ in range(2):
            self.code <<= self.left
            self.push()
        if self.out[-1] != 0xFF:
            self.out.append(0xFF)
        return bytes(self.out[1:] + [0xAC])

    def number(self, name, value):
        """`None` says that there is none."""
        size = abs(value or 0)
        kind = sum(size >= first for first in (4, 20, 84, 340, 4436))
        count, first = [(2, 0), (4, 4), (6, 20), (8, 84), (12, 340), (32, 4436)][kind]
        bits = [int(value is None or value < 0)] + [1] * kind + [0] * (kind < 5)
        bits += [size - first >> place & 1 for place in reversed(range(count))]
        before = 1
        for bit in bits:
            self.put((name, before), bit)
            before = before << 1 | bit if before < 256 else (before << 1 | bit) & 511 | 256

    def letter(self, number, count):
        before = 1
        for place in reversed(range(count)):
            bit = number >> place & 1
            self.put(("letter", before), bit)
            before = before << 1 | bit


FREE = {0: [(3, -1), (-3, -1), (2, -2), (-2, -2)], 1: [(3, -1)], 2: [(2, -1)], 3: [(2, -1)]}
# The dots before this one in the order of their places in the pattern; `None` is a free one.
BEFORE = {
    0: [(-1, 0), (-2, 0), (-3, 0), (-4, 0), None, (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), None, None, (1, -2), (0, -2), (-1, -2), None],
    1: [(-1, 0), (-2, 0), (-3, 0), None, (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (2, -2), (1, -2), (0, -2), (-1, -2)],
    2: [(-1, 0), (-2, 0), None, (1, -1), (0, -1), (-1, -1), (-2, -1), (1, -2), (0, -2), (-1, -2)],
    3: [(-1, 0), (-2, 0), (-3, 0), (-4, 0), None, (1, -1), (0, -1), (-1, -1), (-2, -1), (-3, -1)],
}
REPEATS = {0: 0x9B25, 1: 0x0795, 2: 0x00E5, 3: 0x0195}


def dot(picture, x, y):
    return int(0 <= y < picture.shape[0] and 0 <= x < picture.shape[1] and picture[y, x])


def dots(coder, picture, template=0, free=None, repeats=False, skip=None):
    free = iter(free or FREE[template])
    places = [place or next(free) for place in BEFORE[template]]
    was = 0
    for y in range(picture.shape[0]):
        if repeats:
            same = int((picture[y] == (picture[y - 1] if y else 0)).all())
            coder.put(("dots", REPEATS[template]), same ^ was)
            was = same
            if same:
                continue
        for x in range(picture.shape[1]):
            if skip is None or not skip[y, x]:
                pattern = sum(dot(picture, x + right, y + down) << place for place, (right, down) in enumerate(places))
                coder.put(("dots", pattern), int(picture[y, x]))


def correct(coder, picture, earlier, moved=(0, 0), short=False, free=((-1, -1), (-1, -1)), repeats=False):
    """The bits of `picture`, foretold from `earlier`, which lies so far to the right and down."""
    if short:
        now, before = [(-1, 0), (1, -1), (0, -1), (-1, -1)], [(1, 1), (0, 1), (1, 0), (0, 0), (-1, 0), (0, -1)]
    else:
        now = [(-1, 0), (1, -1), (0, -1), free[0]]
        before = [(1, 1), (0, 1), (-1, 1), (1, 0), (0, 0), (-1, 0), (1, -1), (0, -1), free[1]]
    was = 0
    for y in range(picture.shape[0]):
        around = [{dot(earlier, x - moved[0] + right, y - moved[1] + down) for right in (-1, 0, 1) for down in (-1, 0, 1)}
                  for x in range(picture.shape[1])]
        plain = [len(values) == 1 for values in around]
        same = int(repeats and all(not is_plain or values == {int(value)} for is_plain, values, value in zip(plain, around, picture[y])))
        if repeats:
            coder.put(("correct", 1 << len(now) + before.index((0, 0))), same ^ was)
            was = same
        for x in range(picture.shape[1]):
            if same and plain[x]:
                continue
            bits = [dot(picture, x + right, y + down) for right, down in now]
            bits += [dot(earlier, x - moved[0] + right, y - moved[1] + down) for right, down in before]
            coder.put(("correct", sum(bit << place for place, bit in enumerate(bits))), int(picture[y, x]))


# Of each table of annex B: the first number, the lengths of codes and ranges, and the codes for below, above and no number.
TABLES = {
    1: (0, [(1, 4), (2, 8), (3, 16)], 0, 3, 0),
    2: (0, [(1, 0), (2, 0), (3, 0), (4, 3), (5, 6)], 0, 6, 6),
    3: (-256, [(8, 8), (1, 0), (2, 0), (3, 0), (4, 3), (5, 6)], 8, 7, 6),
    4: (1, [(1, 0), (2, 0), (3, 0), (4, 3), (5, 6)], 0, 5, 0),
    5: (-255, [(7, 8), (1, 0), (2, 0), (3, 0), (4, 3), (5, 6)], 7, 6, 0),
    6: (-2048, [(5, 10), (4, 9), (4, 8), (4, 7), (5, 6), (5, 5), (4, 5), (2, 7), (3, 7), (3, 8), (4, 9), (4, 10)], 6, 6, 0),
    7: (-1024, [(4, 9), (3, 8), (4, 7), (5, 6), (5, 5), (4, 5), (4, 5), (5, 5), (5, 6), (4, 7), (3, 8), (3, 9), (3, 10)], 5, 5, 0),
    8: (-15, [(8, 3), (9, 1), (8, 1), (9, 0), (7, 0), (4, 0), (2, 1), (5, 0), (6, 0), (3, 4), (6, 1), (4, 4), (4, 5), (5, 6), (5, 7),
              (6, 7), (7, 8), (6, 10)], 9, 9, 2),
    9: (-31, [(8, 4), (9, 2), (8, 2), (9, 1), (7, 1), (4, 1), (3, 1), (3, 1), (5, 1), (6, 1), (3, 5), (6, 2), (4, 5), (4, 6), (5, 7),
              (5, 8), (6, 8), (7, 9), (6, 11)], 9, 9, 2),
    10: (-21, [(7, 4), (8, 0), (7, 0), (5, 0), (2, 2), (5, 0), (6, 0), (7, 0), (8, 0), (2, 6), (5, 5), (6, 5), (6, 6), (6, 7), (6, 8),
               (6, 9), (6, 10), (7, 11)], 8, 8, 2),
    11: (1, [(1, 0), (2, 1), (4, 0), (4, 1), (5, 1), (5, 2), (6, 2), (7, 2), (7, 3), (7, 4), (7, 5), (7, 6)], 0, 7, 0),
    12: (1, [(1, 0), (2, 0), (3, 1), (5, 0), (5, 1), (6, 1), (7, 0), (7, 1), (7, 2), (7, 3), (7, 4), (8, 5)], 0, 8, 0),
    13: (1, [(1, 0), (3, 0), (4, 0), (5, 0), (4, 1), (3, 3), (6, 1), (6, 2), (6, 3), (6, 4), (6, 5), (7, 6)], 0, 7, 0),
    14: (-2, [(3, 0), (3, 0), (1, 0), (3, 0), (3, 0)], 0, 0, 0),
    15: (-24, [(7, 4), (6, 2), (5, 1), (4, 0), (3, 0), (1, 0), (3, 0), (4, 0), (5, 1), (6, 2), (7, 4)], 7, 7, 0),
}


def codes(lengths):
    made, code = {}, 0
    for length in range(1, max(lengths, default=0) + 1):
        code <<= 1
        for index, own in enumerate(lengths):
            if own == length:
                made[index] = f"{code:0{length}b}"
                code += 1
    return made


class Table:
    def __init__(self, first, ranges, below, above, none):
        self.told = first, ranges, below, above, none
        self.codes = codes([length for length, _ in ranges] + [below, above, none])

    def bits(self, value):
        low, ranges, *_ = self.told
        if value is None:
            return self.codes[len(ranges) + 2]
        if value < low:
            return self.codes[len(ranges)] + f"{low - 1 - value:032b}"
        for index, (_, count) in enumerate(ranges):
            if value < low + (1 << count):
                return self.codes[index] + (f"{value - low:0{count}b}" if count else "")
            low += 1 << count
        return self.codes[len(ranges) + 1] + f"{value - low:032b}"

    def body(self, of_length=4, of_range=5):
        """As a part of the file."""
        low, ranges, below, above, none = self.told
        high = low + sum(1 << count for _, count in ranges)
        bits = "".join(f"{length:0{of_length}b}{count:0{of_range}b}" for length, count in ranges)
        bits += "".join(f"{length:0{of_length}b}" for length in ([below, above, none] if none else [below, above]))
        return struct.pack(">Bii", bool(none) | of_length - 1 << 1 | of_range - 1 << 4, low, high) + whole(bits)


def whole(bits):
    bits += "0" * (-len(bits) % 8)
    return bytes(int(bits[at:at + 8], 2) for at in range(0, len(bits), 8))


class Words:
    """Numbers told by the codes of tables; takes the place of the arithmetic coder."""

    def __init__(self, tables, letters):
        self.bits, self.tables, self.letters = "", tables, letters

    def number(self, name, value):
        table = self.tables[name]
        self.bits += f"{value:0{table}b}" if isinstance(table, int) and table else "" if table == 0 else table.bits(value)

    def letter(self, number, _):
        self.bits += self.letters[number]

    def bytes(self, data):
        self.bits += "0" * (-len(self.bits) % 8) + "".join(f"{byte:08b}" for byte in data)

    def end(self):
        return whole(self.bits)


def packed(picture):
    return np.packbits(picture, axis=1).tobytes()


def bits_for(count):
    return (count - 1).bit_length()


def corrected(coder, letter, changed, moved, own, known, **how):
    """Tells how a letter is corrected; `own` are the names of the numbers."""
    wider, higher = changed.shape[1] - letter.shape[1], changed.shape[0] - letter.shape[0]
    if len(own) == 4:
        coder.number(own[0], wider)
        coder.number(own[1], higher)
        lies = ((wider >> 1) + moved[0], (higher >> 1) + moved[1])
    else:
        lies = moved
    coder.number(own[-2], moved[0])
    coder.number(own[-1], moved[1])
    if isinstance(coder, Coder):
        correct(coder, changed, letter, lies, **how)
        return
    dots_only = Coder()
    dots_only.known = known
    correct(dots_only, changed, letter, lies, **how)
    data = dots_only.end()
    coder.number("size", len(data))
    coder.bytes(data)


def rows(coder, letters, lines, count, *, row=0, turned=False, apart=0, known=None, corrections=False, **how):
    """`lines` holds for each row its place, and for each letter in it: how far along it stands, how far below the row, its number and
    maybe a changed picture with how far that is moved."""
    # Most tables have no number for a first row at the top edge, so the count begins a row above.
    coder.number("down", 1)
    at_row, begun = -(1 << row), 0
    for place, line in lines:
        coder.number("down", place - at_row >> row)
        at_row = place
        at = None
        for along, below, number, *change in line:
            letter = change[0][0] if change else letters[number]
            length = letter.shape[0 if turned else 1]
            if at is None:
                coder.number("start", along - begun)
                begun = along
            else:
                coder.number("step", along - at - apart)
            at = along + length - 1
            if row:
                coder.number("below", below)
            coder.letter(number, count)
            if corrections:
                coder.number("is corrected", int(bool(change)))
                if change:
                    corrected(coder, letters[number], *change[0], ("wider", "higher", "right", "lower"), known, **how)
        coder.number("step", None)


def part(number, kind, body, needs=(), page=1, length=None):
    size = 1 if number <= 256 else 2 if number <= 65536 else 4
    count = bytes([len(needs) << 5]) if len(needs) < 5 else struct.pack(">I", 7 << 29 | len(needs)) + bytes((len(needs) + 8) // 8)
    return (struct.pack(">IB", number, kind) + count + b"".join(need.to_bytes(size, "big") for need in needs) + bytes([page])
            + struct.pack(">I", len(body) if length is None else length) + body)


def page(width, height, black=False, stripes=0):
    return part(0, 48, struct.pack(">IIIIBH", width, height or 0xFFFFFFFF, 0, 0, black << 2, 0x8000 | stripes if stripes else 0))


def region(picture_or_size, x=0, y=0, how=OR):
    height, width = getattr(picture_or_size, "shape", picture_or_size)
    return struct.pack(">IIiiB", width, height, x, y, how)


def places(free):
    return b"".join(struct.pack("bb", *place) for place in free)


def dots_part(number, picture, *, kind=39, x=0, y=0, how=OR, template=0, free=None, repeats=False, open_end=False):
    coder = Coder()
    dots(coder, picture, template, free, repeats)
    body = region(picture, x, y, how) + bytes([template << 1 | repeats << 3]) + places(free or FREE[template]) + coder.end()
    if open_end:
        return part(number, 38, body + struct.pack(">I", picture.shape[0]), length=0xFFFFFFFF)
    return part(number, kind, body)


def correction_part(number, picture, earlier, needs=(), *, kind=43, x=0, y=0, how=REPLACE, short=False, free=((-1, -1), (-1, -1)), repeats=False):
    coder = Coder()
    correct(coder, picture, earlier, (0, 0), short, free, repeats)
    body = region(picture, x, y, how) + bytes([short | repeats << 1]) + (b"" if short else places(free)) + coder.end()
    return part(number, kind, body, needs)


def letters_body(letters, *, earlier=(), template=0, free=None, given=None, coder=None, goes_on=False, keeps=False):
    """Letters in the order in which they are given; those of one height have to stand beside each other, the lower ones first."""
    coder = coder or Coder()
    height = 0
    at = 0
    while at < len(letters):
        high = letters[at].shape[0]
        coder.number("height", high - height)
        height, width = high, 0
        while at < len(letters) and letters[at].shape[0] == high:
            coder.number("width", letters[at].shape[1] - width)
            width = letters[at].shape[1]
            dots(coder, letters[at], template, free)
            at += 1
        coder.number("width", None)
    given = runs(coder, len(earlier) + len(letters), given)
    flags = template << 10 | goes_on << 8 | keeps << 9
    return struct.pack(">H", flags) + places(free or FREE[template]) + struct.pack(">II", given, len(letters)) + coder.end()


def runs(coder, count, given=None):
    """Which letters are given on; all of them if nothing is said."""
    given = set(range(count) if given is None else given)
    at, is_given = 0, False
    while at < count:
        end = at
        while end < count and (end in given) == is_given:
            end += 1
        coder.number("run", end - at)
        at, is_given = end, not is_given
    return len(given)


def made_body(letters, new, *, short=False, free=((-1, -1), (-1, -1)), tables=False):
    """New letters made of others: `(picture, [(number, moved)])` for a corrected one, `(picture, lines)` for several beside each other,
    where `lines` is as in `rows`."""
    all_letters = list(letters)
    count = bits_for(len(letters) + len(new))
    how = {"short": short, "free": free}
    if tables:
        count = max(count, 1)
        known = Table(*TABLES[15])
        coder = Words({"height": Table(*TABLES[4]), "width": Table(*TABLES[2]), "parts": Table(*TABLES[1]), "run": Table(*TABLES[1]),
                       "start": Table(*TABLES[6]), "step": Table(*TABLES[8]), "down": Table(*TABLES[11]), "wider": known, "higher": known,
                       "right": known, "lower": known, "size": Table(*TABLES[1]), "is corrected": 1},
                      codes([count] * (len(letters) + len(new))))
    else:
        coder = Coder()
    known, height, width = {}, 0, 0
    for index, (picture, parts) in enumerate(new):
        if picture.shape[0] != height:
            if index:
                coder.number("width", None)
            coder.number("height", picture.shape[0] - height)
            height, width = picture.shape[0], 0
        coder.number("width", picture.shape[1] - width)
        width = picture.shape[1]
        if isinstance(parts[0][1], tuple):
            coder.number("parts", 1)
            coder.letter(parts[0][0], count)
            corrected(coder, all_letters[parts[0][0]], picture, parts[0][1], ("right", "lower"), known, **how)
        else:
            coder.number("parts", sum(len(line) for _, line in parts))
            rows(coder, all_letters, parts, count, known=known, corrections=True, **how)
        all_letters.append(picture)
    coder.number("width", None)
    given = runs(coder, len(all_letters))
    body = struct.pack(">H", tables | 2 | short << 12) + (b"" if tables else places(FREE[0])) + (b"" if short else places(free))
    return body + struct.pack(">II", given, len(new)) + coder.end()


def letters_by_tables(letters, *, height=4, width=2, own=None, as_fax=None):
    """Letters of one height are one picture, plain or packed by `as_fax`."""
    own = own or {}
    tables = {"height": own.get("height", Table(*TABLES[height])), "width": own.get("width", Table(*TABLES[width])),
              "together": own.get("together", Table(*TABLES[1])), "run": Table(*TABLES[1])}
    coder = Words(tables, None)
    before, at = 0, 0
    while at < len(letters):
        line = [letter for letter in letters if letter.shape[0] == letters[at].shape[0]]
        coder.number("height", line[0].shape[0] - before)
        before, wide = line[0].shape[0], 0
        for letter in line:
            coder.number("width", letter.shape[1] - wide)
            wide = letter.shape[1]
        coder.number("width", None)
        together = np.hstack(line)
        data = as_fax(together) if as_fax else packed(together)
        coder.number("together", len(data) if as_fax else 0)
        coder.bytes(data)
        at += len(line)
    given = runs(coder, len(letters))
    choice = lambda name, usual, table: 3 if name in own else usual.index(table)  # noqa: E731
    flags = 1 | choice("height", (4, 5), height) << 2 | choice("width", (2, 3), width) << 4 | ("together" in own) << 6
    return struct.pack(">HII", flags, given, len(letters)) + coder.end()


def text_body(size, letters, lines, *, x=0, y=0, how=OR, own_how=OR, row=0, corner=TOP_LEFT, turned=False, black=False, apart=0, corrections=False,
              short=False, free=((-1, -1), (-1, -1)), tables=None):
    """`tables` names the table for each number, or gives one of its own."""
    count = sum(len(line) for _, line in lines)
    flags = (tables is not None) | corrections << 1 | row << 2 | corner << 4 | turned << 6 | own_how << 7 | black << 9
    flags |= (apart & 31) << 10 | short << 15
    chosen = head = b""
    if tables is None:
        coder = Coder()
    else:
        usual = {"start": (6, 7), "step": (8, 9, 10), "down": (11, 12, 13), "wider": (14, 15), "higher": (14, 15), "right": (14, 15),
                 "lower": (14, 15), "size": (1,)}
        bits, named = 0, {}
        for at, (name, known) in enumerate(usual.items()):
            table = tables.get(name, known[0])
            is_own = isinstance(table, Table)
            bits |= (3 if is_own and name != "size" else 1 if is_own else known.index(table)) << 2 * at
            named[name] = table if is_own else Table(*TABLES[table])
        lengths = tables.get("letters") or [max(1, bits_for(len(letters)))] * len(letters)
        told = [0] * 35
        for length in {*lengths, 33, 34}:
            told[length] = 6
        words = codes(told)
        head, at = "".join(f"{length:04b}" for length in told), 0
        while at < len(lengths):
            end = at
            while end < len(lengths) and lengths[end] == 0 and end - at < 138:
                end += 1
            if end - at >= 11:
                head += words[34] + f"{end - at - 11:07b}"
            elif end - at >= 3:
                head += words[33] + f"{end - at - 3:03b}"
            else:
                end = at + 1
                head += words[lengths[at]]
            at = end
        chosen, head = struct.pack(">H", bits), whole(head)
        coder = Words(named | {"below": row, "is corrected": 1}, codes(lengths))
    hints = {"short": short, "free": free} if corrections else {}
    rows(coder, letters, lines, bits_for(len(letters)), row=row, turned=turned, apart=apart, known={}, corrections=corrections,
         **hints)
    return (region(size, x, y, how) + struct.pack(">H", flags) + chosen + (places(free) if corrections and not short else b"")
            + struct.pack(">I", count) + head + coder.end())


def patterns_body(patterns, *, template=0, as_fax=None):
    all_of_them = np.hstack(patterns)
    high, wide = patterns[0].shape
    if as_fax:
        data = as_fax(all_of_them)
    else:
        coder = Coder()
        dots(coder, all_of_them, template, [(-wide, 0), *FREE[0][1:]][:len(FREE[template])])
        data = coder.end()
    return struct.pack(">BBBI", bool(as_fax) | template << 1, wide, high, len(patterns) - 1) + data


def halftone_body(size, numbers, patterns, *, x=0, y=0, how=OR, own_how=OR, left=0, top=0, right=0, below=0, template=0, skips=False, black=False,
                  as_fax=None):
    """`right` and `below` are the step from one pattern to the next, and `left` and `top` the first place, in 256ths of a dot."""
    skip = None
    if skips:
        grid_y, grid_x = np.mgrid[:numbers.shape[0], :numbers.shape[1]]
        at_x, at_y = (left + grid_y * below + grid_x * right) >> 8, (top + grid_y * right - grid_x * below) >> 8
        high, wide = patterns[0].shape
        skip = (at_x + wide <= 0) | (at_x >= size[1]) | (at_y + high <= 0) | (at_y >= size[0])
    coder, data = Coder(), b""
    above = np.zeros(numbers.shape, int)
    for place in reversed(range(bits_for(len(patterns)))):
        bit = numbers >> place & 1
        plane = (bit ^ above).astype(bool)
        if skips:
            plane &= ~skip
        if as_fax:
            data += as_fax(plane)
        else:
            dots(coder, plane, template, [(3 if template <= 1 else 2, -1), *FREE[0][1:]][:len(FREE[template])], skip=skip)
        above = bit
    flags = bool(as_fax) | template << 1 | skips << 3 | own_how << 4 | black << 7
    return (region(size, x, y, how) + struct.pack(">BIIiiHH", flags, numbers.shape[1], numbers.shape[0], left, top, right, below)
            + (data or coder.end()))
