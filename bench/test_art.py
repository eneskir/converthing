"""Illustrator files with layers, spot inks and overprint, made here, become PDF files that say the same, and CorelDRAW files
that keep the names. The results are read by pypdf, PDFium and the reader of `cdr_read.py`.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import json
import re
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import numpy as np
import pypdf
import pypdfium2

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from cdr_read import Package  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_layers import Drawn  # noqa: E402

LAYERS = ["Cut", "Art", "Inner", "Hidden", "Asleep"]
CONTENT = b"""/OC /Art BDC q 0 0.8 0.2 0 k 20 20 80 60 re f
/OC /Inner BDC 0.9 0 0 0 k 30 30 20 20 re f 1 0 0 0 k 60 30 20 20 re f EMC
/OC /Asleep BDC 0 0 1 0 k 5 5 9 9 re f EMC Q EMC
/OC /Hidden BDC q 0 0 0 1 k 110 20 40 40 re f Q EMC
/OC /Cut BDC q /Over gs /Spot CS 1 SCN 2 w 10 10 180 80 re S Q EMC"""


def art(path):
    """An Illustrator file: a PDF with Illustrator's own data beside the page."""
    names = {name: 10 + at for at, name in enumerate(LAYERS)}
    listed = " ".join(f"{number} 0 R" for number in names.values())
    parts = {
        1: f"<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[{listed}]/D<</Order[{listed}]"
        f"/OFF[{names['Hidden']} 0 R {names['Asleep']} 0 R]/Locked[{names['Cut']} 0 R]>>>>>>",
        2: "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        3: "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</ExtGState<</Over<</OP true/op true/OPM 1>>>>"
        "/ColorSpace<</Spot[/Separation/CutContour/DeviceCMYK<</FunctionType 2/Domain[0 1]/C0[0 0 0 0]/C1[0 1 0 0]/N 1>>]>>"
        "/Properties<<" + "".join(f"/{name} {number} 0 R" for name, number in names.items()) + ">>>>"
        "/PieceInfo<</Illustrator<</LastModified(D:20260101)/Private 5 0 R>>>>>>",
        5: "<</AIPrivateData1 6 0 R/NumBlock 1>>",
    }
    parts |= {number: f"<</Type/OCG/Name({name})>>" for name, number in names.items()}
    parts = {number: part.encode() for number, part in parts.items()}
    own = b"%AI only" * 500
    parts[4] = b"<</Length %d>>stream\n%s\nendstream" % (len(CONTENT), CONTENT)
    parts[6] = b"<</Length %d>>stream\n%s\nendstream" % (len(own), own)
    write(path, parts)


def write(path, parts):
    """A PDF of these objects by their numbers, of which the first is the catalogue."""
    out, places = bytearray(b"%PDF-1.6\n"), {}
    for number, part in sorted(parts.items()):
        places[number] = len(out)
        out += b"%d 0 obj\n%s\nendobj\n" % (number, part)
    start, size = len(out), max(parts) + 1
    out += b"xref\n0 %d\n0000000000 65535 f \n" % size
    for number in range(1, size):
        out += b"%010d 00000 n \n" % places[number] if number in places else b"0000000000 00000 f \n"
    out += b"trailer<</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (size, start)
    path.write_bytes(out)


def of_objects(path, content, resources, layers="", more=None):
    """A page of 200 by 100."""
    content = content.encode()
    parts = {
        1: f"<</Type/Catalog/Pages 2 0 R{layers}>>",
        2: "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        3: f"<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<<{resources}>>>>",
    } | (more or {})
    parts = {number: part.encode() for number, part in parts.items()}
    write(path, parts | {4: b"<</Length %d>>stream\n%s\nendstream" % (len(content), content)})


def drawn(path):
    document = pypdfium2.PdfDocument(path)
    try:
        return document[0].render(scale=3).to_numpy().copy()
    finally:
        document.close()


def layers(path):
    """The names of the layers, and of those that are hidden and locked."""
    settings = pypdf.PdfReader(path).trailer["/Root"]["/OCProperties"]
    shown = settings["/D"]
    names = lambda listed: sorted(str(part.get_object()["/Name"]) for part in listed)  # noqa: E731
    return names(settings["/OCGs"]), names(shown.get("/OFF", [])), names(shown.get("/Locked", []))


class OfIllustrator(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        holder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(holder.cleanup)
        cls.folder = Path(holder.name)
        cls.source = cls.folder / "art.ai"
        art(cls.source)

    def made(self, to, source=None):
        source = source or self.source
        out = Path(tempfile.mkdtemp(dir=self.folder))
        run = subprocess.run([self.program, source, out, "--to", to], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        return out / f"{source.stem}.{to}", run.stdout + run.stderr

    def told(self, result):
        report = result.with_name(f"{result.stem}.report.json")
        return [(loss["layer"], loss["what"]) for loss in json.loads(report.read_text(encoding="utf-8"))["losses"]]

    def test_a_pdf_keeps_layers_inks_and_overprint(self):
        result, _ = self.made("pdf")
        self.assertEqual(layers(result), (sorted(LAYERS), ["Asleep", "Hidden"], ["Cut"]))
        self.assertEqual(layers(result), layers(self.source))
        page = pypdf.PdfReader(result).pages[0]
        self.assertEqual(page.get_contents().get_data().split(), CONTENT.split())
        self.assertEqual(page["/Resources"]["/ColorSpace"]["/Spot"][1], "/CutContour")
        over = page["/Resources"]["/ExtGState"]["/Over"]
        self.assertEqual((over["/OP"], over["/op"], over["/OPM"]), (True, True, 1))
        np.testing.assert_array_equal(drawn(result), drawn(self.source))

    def test_what_only_illustrator_reads_stays_behind_and_is_told(self):
        result, said = self.made("pdf")
        self.assertNotIn("/PieceInfo", pypdf.PdfReader(result).pages[0])
        self.assertNotIn(b"%AI only", result.read_bytes())
        self.assertIn("what its program kept in it for editing is not there", said)

    def test_a_cdr_keeps_the_names_of_layers_groups_and_spot_inks(self):
        result, _ = self.made("cdr")
        [page] = Drawn(result).pages
        by_name = {layer["name"]: layer for layer in page}
        self.assertEqual({name: layer["seen"] for name, layer in by_name.items()}, {"Art": True, "Art/Asleep": False, "Hidden": False, "Cut": True})
        self.assertEqual([name for name, layer in by_name.items() if layer["locked"]], ["Cut"])
        [_, inner] = by_name["Art"]["items"]
        self.assertEqual((inner["name"], len(inner["items"])), ("Inner", 2))
        self.assertEqual([item["name"] for item in by_name["Cut"]["items"]], ["CutContour"])
        told = self.told(result)
        self.assertIn(("Art", "hidden layer in a group written as a layer of its own"), told)
        self.assertNotIn(("Cut", "overprint left out"), told)
        with zipfile.ZipFile(result) as parts:
            styles = re.findall(rb'"overprint":"1".{0,40}', b"".join(parts.read(name) for name in parts.namelist()))
        self.assertEqual(len(styles), 1, "only the outline of the ink that cuts")
        # CorelDRAW goes by the tables of fills and outlines, not by the styles.
        tables = [(part.name, any(part.data[{"fild": 69, "outl": 155}[part.name] :][:1])) for part in Package(result).root.walk() if part.name in ("fild", "outl")]
        self.assertEqual([name for name, is_over in tables if is_over], ["outl"])

    def test_a_cdr_keeps_the_overprint_of_gradients(self):
        ramp = "/FunctionType 2/Domain[0 1]/N 1"
        spaces = {
            "Ink": (f"[/Separation/Gold/DeviceCMYK<<{ramp}/C0[0 0 0 0]/C1[0 0.2 0.8 0.1]>>]", "/C0[0.2]/C1[1]"),
            "Mix": ("/DeviceCMYK", "/C0[1 0 0 0]/C1[0 1 0 0]"),
            "Light": ("/DeviceRGB", "/C0[1 0 0]/C1[0 0 1]"),
        }
        patterns = "".join(
            f"/{name}<</PatternType 2/Shading<</ShadingType 2/ColorSpace {space}/Coords[0 0 200 0]/Extend[true true]"
            f"/Function<<{ramp}{ends}>>>>>>" for name, (space, ends) in spaces.items()
        )
        states = "/ExtGState<</Over<</op true/OP true/OPM 1>>/Off<</op false/OP false>>>>"
        for name, state, is_kept in (("Ink", "Over", True), ("Mix", "Over", True), ("Light", "Over", False), ("Mix", "Off", None)):
            with self.subTest(name=name, state=state):
                source = self.folder / f"{name}{state}.pdf"
                of_objects(source, f"/{state} gs /Pattern cs /{name} scn 10 10 180 80 re f", f"/Pattern<<{patterns}>>{states}")
                result, _ = self.made("cdr", source)
                # The angle of the screen, 45 degrees, stands behind it.
                angle = (45_000_000).to_bytes(4, "little")
                fills = [part.data for part in Package(result).root.walk() if part.name == "fild" and part.data[12:14] == b"\x02\x00"]
                over = [int.from_bytes(fill[: fill.index(angle)][-4:], "little") for fill in fills]
                self.assertEqual(over, [int(is_kept is True)])
                self.assertEqual("overprint left out" in [what for _, what in self.told(result)], is_kept is False)

    def test_each_layer_keeps_its_own_lock(self):
        names = {10: "Same", 11: "Same", 12: "Inner", 13: "Open", 14: "Deep"}
        listed = " ".join(f"{number} 0 R" for number in names)
        layers = f"/OCProperties<</OCGs[{listed}]/D<</Order[{listed}]/OFF[14 0 R]/Locked[11 0 R 12 0 R 14 0 R]>>>>"
        square = "0 0 0 1 k 10 10 20 20 re f 40 10 20 20 re f"
        content = f"/OC /L10 BDC {square} EMC /OC /L11 BDC {square} /OC /L12 BDC {square} EMC EMC"
        content += f" /OC /L13 BDC {square} /OC /L12 BDC {square} EMC /OC /L14 BDC {square} EMC EMC"
        listed = "".join(f"/L{number} {number} 0 R" for number in names)
        source = self.folder / "locks.pdf"
        of_objects(source, content, f"/Properties<<{listed}>>", layers, {number: f"<</Type/OCG/Name({name})>>" for number, name in names.items()})
        result, _ = self.made("cdr", source)
        [page] = Drawn(result).pages
        found = [(layer["name"], layer["seen"], layer["locked"]) for layer in page]
        self.assertEqual(found, [("Same", True, False), ("Same", True, True), ("Open", True, False), ("Open/Deep", False, True)])
        # In a locked layer it is locked as well.
        self.assertEqual([loss for loss in self.told(result) if "lock" in loss[1]], [("Open", "lock of a layer left out")])


if __name__ == "__main__":
    unittest.main()
