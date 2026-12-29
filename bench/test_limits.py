"""Small files that ask for more than any computer has are done or refused at once, and never take the memory or the time of
the whole computer.

Usage: python -X utf8 -m unittest discover -s bench -p "test_limits.py"   (from the repository root)
"""
import json
import subprocess
import sys
import tempfile
import unittest
import zipfile
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from test_converter import build  # noqa: E402
from test_packed import most_memory  # noqa: E402

SOON = 120
OFFICE = "urn:oasis:names:tc:opendocument:xmlns:{0}:1.0"


def drawing(*parts: object) -> str:
    return "\n".join(map(str, (0, "SECTION", 2, "ENTITIES", *parts, 0, "ENDSEC", 0, "EOF"))) + "\n"


def paper() -> bytes:
    """Its index is a stream of half a gigabyte, all zeros."""
    packer = zlib.compressobj(9)
    packed = b"".join(packer.compress(bytes(1 << 20)) for _ in range(512)) + packer.flush()
    head = f"/Type /XRef /Size {1 << 29} /W [0 1 0] /Root 1 0 R /Filter /FlateDecode /Length {len(packed)}"
    return b"%PDF-1.5\n5 0 obj\n<<" + head.encode() + b">>\nstream\n" + packed + b"\nendstream\nendobj\nstartxref\n9\n%%EOF\n"


def document(path: Path) -> None:
    names = " ".join(f'xmlns:{name}="{OFFICE.format(name)}"' for name in ("office", "text", "table"))
    cell = f'<table:table-cell table:number-columns-repeated="1000"><text:p>{"A" * 20000}</text:p></table:table-cell>'
    row = f'<table:table-row table:number-rows-repeated="1000">{cell}</table:table-row>'
    body = f"<office:body><office:text><table:table>{row}</table:table></office:text></office:body>"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as parts:
        parts.writestr("mimetype", "application/vnd.oasis.opendocument.text")
        parts.writestr("content.xml", f"<office:document-content {names}>{body}</office:document-content>")


class Limits(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)

    def ask(self, source: Path, to: str, most: int, is_done: bool) -> str:
        """The text of the result, or what the program says instead. `most` is how many megabytes it may take."""
        out = self.home / "out"
        child = subprocess.Popen([self.program, source, out, "--to", to], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        try:
            told = child.communicate(timeout=SOON)[0].decode("utf-8", "replace")
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate()
            self.fail("it does not end")
        self.assertEqual(child.returncode, 0 if is_done else 1, told[:500])
        self.assertLess(most_memory(child) >> 20, most)
        return (out / f"{source.stem}.{to}").read_text(encoding="utf-8") if is_done else told

    def put(self, name: str, text: str) -> Path:
        path = self.home / name
        path.write_text(text, encoding="utf-8", newline="")
        return path

    def test_turns_without_end(self):
        arc = (0, "ARC", 10, 0, 20, 0, 40, 10, 50, 0, 51, "1e30")
        ellipse = (0, "ELLIPSE", 10, 0, 20, 0, 11, 10, 21, 0, 40, 0.5, 41)
        for name, parts in (("arc", arc), ("wide", (*ellipse, 0, 42, "1e12")), ("back", (*ellipse, "1e12", 42, 0))):
            with self.subTest(name):
                self.assertLess(len(self.ask(self.put(f"{name}.dxf", drawing(*parts)), "svg", 200, True)), 5000)

    def test_an_index_of_half_a_gigabyte(self):
        path = self.home / "index.pdf"
        path.write_bytes(paper())
        self.assertLess(path.stat().st_size, 1 << 20)
        self.ask(path, "txt", 1500, False)

    def test_a_table_that_repeats_itself(self):
        document(self.home / "table.odt")
        self.ask(self.home / "table.odt", "txt", 300, False)

    def test_names_of_columns(self):
        for name, columns, rows in (("wide", ("id", "value[10000]"), 20_000), ("deep", ("a" + "[0]" * 100_000, "id"), 50)):
            with self.subTest(name):
                table = self.put(f"{name}.csv", "\n".join([",".join(columns), *(["1,2"] * rows)]))
                self.assertEqual(list(json.loads(self.ask(table, "json", 200, True))[0]), list(columns))

    def test_values_that_point_to_a_long_one(self):
        text = f"original: &a {'A' * 1_000_000}\ncopies: [{', '.join(['*a'] * 20_000)}]\n"
        self.ask(self.put("long.yaml", text), "json", 200, False)

    def test_a_body_without_any_corners(self):
        shapes = [{"attributes": {"POSITION": 0}}] * 4
        lists = [{"componentType": 5126, "count": 66_000_000, "type": "VEC3"}]
        body = {"asset": {"version": "2.0"}, "accessors": lists, "meshes": [{"primitives": shapes}]}
        self.ask(self.put("body.gltf", json.dumps(body)), "stl", 200, False)


if __name__ == "__main__":
    unittest.main()
