"""Checks that the harness passes a faithful engine and fails each kind of broken one.

Usage: python -I -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import json
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import judge  # noqa: E402
from psd_read import read_psd, walk  # noqa: E402


def art(seed, height=40, width=60):
    random = np.random.default_rng(seed)
    pixels = random.integers(0, 256, (height, width, 4), np.uint8)
    pixels[..., 3] = np.where(np.arange(width) < width // 2 + seed, 255, 0)
    return pixels


def scene():
    """Bottom to top. A mask is a full-canvas grey picture."""
    mask = np.tile(np.linspace(0, 255, 60, dtype=np.uint8), (40, 1))
    return [
        {"name": "Zemin", "pixels": art(1)},
        {"name": "Grup", "children": [
            {"name": "Gölge", "pixels": art(2), "blend": b"mul ", "opacity": 128},
            {"name": "Işık", "pixels": art(3), "clipped": True, "mask": mask}]},
        {"name": "Gizli", "pixels": art(4), "visible": False}]


def write_psd(path, layers, composite=None, width=60, height=40):
    records, planes = [], []

    def add(name, blend=b"norm", opacity=255, clipped=False, visible=True, pixels=None, mask=None, divider=None):
        rect = (0, 0, height, width) if pixels is not None else (0, 0, 0, 0)
        channels = [(-1, pixels[..., 3])] + [(i, pixels[..., i]) for i in range(3)] if pixels is not None else []
        mask_block = b""
        if mask is not None:
            channels.append((-2, mask))
            mask_block = struct.pack(">iiiiBBxx", 0, 0, height, width, 0, 0)
        tags = b""
        wide = name.encode("utf-16-be")
        unicode_name = struct.pack(">I", len(name)) + wide
        tags += b"8BIMluni" + struct.pack(">I", len(unicode_name)) + unicode_name
        if divider is not None:
            tags += b"8BIMlsct" + struct.pack(">I", 4) + struct.pack(">I", divider)
        extra = struct.pack(">I", len(mask_block)) + mask_block + struct.pack(">I", 0) + b"\0\0\0\0" + tags
        head = struct.pack(">iiiiH", *rect, len(channels))
        head += b"".join(struct.pack(">hI", i, 2 + p.size) for i, p in channels)
        head += b"8BIM" + blend + struct.pack(">BBBB", opacity, clipped, 0 if visible else 2, 0)
        records.append(head + struct.pack(">I", len(extra)) + extra)
        planes.extend(b"\0\0" + p.tobytes() for _, p in channels)

    def add_all(items):
        for item in items:
            if "children" in item:
                add("</Layer group>", divider=3)
                add_all(item["children"])
                add(item["name"], divider=1)
            else:
                add(**item)

    add_all(layers)
    body = struct.pack(">h", len(records)) + b"".join(records) + b"".join(planes)
    body += b"\0" * (len(body) % 2)
    section = struct.pack(">I", len(body)) + body + struct.pack(">I", 0)
    picture = art(9)[..., :3] if composite is None else composite
    Path(path).write_bytes(
        b"8BPS" + struct.pack(">H6xHIIHH", 1, 3, height, width, 8, 3) + struct.pack(">II", 0, 0)
        + struct.pack(">I", len(section)) + section + b"\0\0" + picture.transpose(2, 0, 1).tobytes())


class ReaderTest(unittest.TestCase):
    def test_reads_back_tree_pixels_and_mask(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "a.psd"
            write_psd(path, scene())
            psd = read_psd(path)
        self.assertEqual([p for p, _ in walk(psd.layers)],
                         [("Gizli",), ("Grup",), ("Grup", "Işık"), ("Grup", "Gölge"), ("Zemin",)])
        layers = {p[-1]: layer for p, layer in walk(psd.layers)}
        self.assertEqual((layers["Gölge"].blend, layers["Gölge"].opacity), ("mul ", 128))
        self.assertTrue(layers["Işık"].clipped)
        self.assertFalse(layers["Gizli"].visible)
        np.testing.assert_array_equal(layers["Zemin"].channels[0], art(1)[..., 0])
        np.testing.assert_array_equal(layers["Işık"].channels[-2], scene()[1]["children"][1]["mask"])


class JudgeTest(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.folder)
        self.output, self.references = self.folder / "out", self.folder / "ref"
        self.output.mkdir()
        self.references.mkdir()

    def judge(self, count=20, break_scene=None, reported=(), broken=1, **bad):
        for i in range(count):
            name, layers, more = f"f{i:02}", scene(), {}
            write_psd(self.references / f"{name}.psd", layers)
            if i < broken:
                more = {k: v for k, v in bad.items() if k == "composite"}
                if break_scene:
                    break_scene(layers)
            write_psd(self.output / f"{name}.psd", layers, **more)
            if i < broken and bad.get("truncate"):
                data = (self.output / f"{name}.psd").read_bytes()
                (self.output / f"{name}.psd").write_bytes(data[:len(data) // 2])
            exit_code = bad.get("exit_code", 0) if i < broken else 0
            (self.output / f"{name}.run.json").write_text(
                json.dumps({"exit code": exit_code, "seconds": 1, "peak MB": 10}), "utf-8")
            (self.output / f"{name}.report.json").write_text(
                json.dumps({"losses": [{"layer": layer, "what": "x"} for layer in reported]}), "utf-8")
        results = [judge.judge_file(f"f{i:02}", self.output, self.references / f"f{i:02}.psd") for i in range(count)]
        return judge.verdict(results)

    def test_faithful_engine_passes(self):
        self.assertEqual(self.judge()["outcome"], "pass")

    def test_too_few_files_never_pass(self):
        self.assertTrue(self.judge(count=19)["outcome"].startswith("not decided"))

    def test_missing_reference_is_not_checked(self):
        self.judge()
        (self.references / "f00.psd").unlink()
        results = [judge.judge_file(f"f{i:02}", self.output, self.references / f"f{i:02}.psd") for i in range(20)]
        self.assertTrue(judge.verdict(results)["outcome"].startswith("not decided"))

    def test_one_different_picture_passes_and_two_fail(self):
        other = art(10)[..., :3]
        self.assertEqual(self.judge(composite=other)["outcome"], "pass")
        self.assertEqual(self.judge(composite=other, broken=2)["outcome"], "fail")

    def test_unreadable_file_fails(self):
        self.assertEqual(self.judge(truncate=True)["outcome"], "fail")

    def test_crash_fails(self):
        self.assertEqual(self.judge(exit_code=1)["outcome"], "fail")

    def test_every_silent_loss_fails_and_a_reported_one_passes(self):
        def group(layers):
            return layers[1]["children"]

        breaks = {
            "blend": lambda s: group(s)[0].update(blend=b"norm"),
            "opacity": lambda s: group(s)[0].update(opacity=255),
            "clipping": lambda s: group(s)[1].update(clipped=False),
            "mask": lambda s: group(s)[1].pop("mask"),
            "visibility": lambda s: s[2].update(visible=True),
            "pixels": lambda s: group(s)[0].update(pixels=art(7)),
        }
        for name, break_scene in breaks.items():
            with self.subTest(name):
                self.assertEqual(self.judge(break_scene=break_scene)["outcome"], "fail")
                self.assertEqual(
                    self.judge(break_scene=break_scene, reported=("Grup/Gölge", "Grup/Işık", "Gizli"))["outcome"], "pass")
        with self.subTest("dropped layer"):
            self.assertEqual(self.judge(break_scene=lambda s: s.pop(0))["outcome"], "fail")


class RunTest(unittest.TestCase):
    def run_engine(self, code, *options):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            (folder / "in").mkdir()
            (folder / "in" / "a.procreate").write_bytes(b"")
            subprocess.run([sys.executable, "-I", "-X", "utf8", str(HERE / "run.py"), str(folder / "in"),
                            str(folder / "out"), *options, "--", sys.executable, "-I", "-c", code],
                           check=True, capture_output=True)
            return json.loads((folder / "out" / "a.run.json").read_text("utf-8"))

    def test_measures_memory_and_exit_code(self):
        run = self.run_engine("x = bytearray(300 << 20); raise SystemExit(3)")
        self.assertEqual(run["exit code"], 3)
        self.assertGreater(run["peak MB"], 290)

    def test_memory_limit_stops_the_engine(self):
        self.assertNotEqual(self.run_engine("x = bytearray(300 << 20)", "--limit-mb", "200")["exit code"], 0)

    def test_timeout_is_a_failure(self):
        self.assertEqual(self.run_engine("import time; time.sleep(30)", "--timeout", "1")["exit code"], -1)


if __name__ == "__main__":
    unittest.main()
