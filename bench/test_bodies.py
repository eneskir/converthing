"""Bodies in three dimensions keep their form, size, side, names and colours in every kind."""

from __future__ import annotations

import io
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from xml.etree import ElementTree

import cv2
import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

KEEP = os.environ.get("KEEP_BODIES")
CORE = "{http://schemas.microsoft.com/3dmanufacturing/core/2015/02}"
MATERIAL = "{http://schemas.microsoft.com/3dmanufacturing/material/2015/02}"
# Of a body that is no box: three sides that differ, so that a turned or mirrored one is seen.
SIDES = np.array([10.0, 20.0, 40.0])


@dataclass
class Shape:
    points: np.ndarray
    faces: np.ndarray
    colours: np.ndarray | None = None
    names: list[str] = field(default_factory=list)

    @property
    def corners(self) -> np.ndarray:
        return self.points[self.faces]

    def volume(self) -> float:
        a, b, c = np.moveaxis(self.corners, 1, 0)
        return float(np.einsum("ij,ij->i", a, np.cross(b, c)).sum() / 6)

    def size(self) -> np.ndarray:
        used = self.corners.reshape(-1, 3)
        return used.max(axis=0) - used.min(axis=0)

    def is_closed(self) -> bool:
        """Whether every edge belongs to two faces that go along it in opposite ways."""
        spots = np.round(self.corners, 4)
        edges: Counter[tuple] = Counter()
        for face in spots:
            for at in range(3):
                edges[tuple(face[at]), tuple(face[(at + 1) % 3])] += 1
        return all(edges[end, start] == count for (start, end), count in edges.items())


def wedge() -> Shape:
    """A box with a corner cut away: it has no side that looks like another."""
    x, y, z = SIDES
    points = np.array([[0, 0, 0], [x, 0, 0], [x, y, 0], [0, y, 0], [0, 0, z], [x, 0, z], [0, y, z]], float)
    faces = [[0, 2, 1], [0, 3, 2], [0, 1, 5], [0, 5, 4], [0, 4, 6], [0, 6, 3], [4, 5, 6], [1, 2, 5], [2, 3, 6], [2, 6, 5]]
    return Shape(points, np.array(faces))


VOLUME = float(np.prod(SIDES)) * 5 / 6


def stl(shape: Shape) -> bytes:
    out = b"made by a test".ljust(80) + struct.pack("<I", len(shape.faces))
    for face in shape.corners:
        out += struct.pack("<12fH", 0, 0, 0, *face.ravel(), 0)
    return out


def read_stl(path: Path) -> Shape:
    data = path.read_bytes()
    count = struct.unpack_from("<I", data, 80)[0]
    assert len(data) == 84 + 50 * count
    faces = np.frombuffer(data, dtype=np.dtype([("way", "<f4", 3), ("at", "<f4", (3, 3)), ("mark", "<u2")]), offset=84)
    ways = np.cross(faces["at"][:, 1] - faces["at"][:, 0], faces["at"][:, 2] - faces["at"][:, 0])
    assert (np.einsum("ij,ij->i", ways, faces["way"]) > 0).all()
    return Shape(faces["at"].reshape(-1, 3).astype(float), np.arange(count * 3).reshape(-1, 3))


def read_ply(path: Path) -> Shape:
    data = path.read_bytes()
    head, body = data.split(b"end_header\n", 1)
    lines = head.decode().splitlines()
    assert lines[1] == "format binary_little_endian 1.0"
    counts = {words[1]: int(words[2]) for words in map(str.split, lines) if words[0] == "element"}
    kinds = {"float": "<f4", "double": "<f8", "uchar": "u1"}
    told = [line.split()[1:] for line in lines if line.startswith("property") and "list" not in line]
    points = np.frombuffer(body, dtype=[(name, kinds[kind]) for kind, name in told], count=counts["vertex"])
    faces = np.frombuffer(body, dtype=np.dtype([("many", "u1"), ("at", "<i4", 3)]), offset=points.nbytes, count=counts["face"])
    assert points.nbytes + faces.nbytes == len(body)
    assert (faces["many"] == 3).all()
    colours = np.stack([points[name] for name in ("red", "green", "blue")], 1) if "red" in points.dtype.names else None
    return Shape(np.stack([points[side] for side in "xyz"], 1).astype(float), faces["at"], colours)


def glb_parts(path: Path) -> tuple[dict, bytes]:
    data = path.read_bytes()
    magic, version, length = struct.unpack_from("<4sII", data)
    assert (magic, version, length) == (b"glTF", 2, len(data))
    size = struct.unpack_from("<I", data, 12)[0]
    assert size % 4 == 0
    return json.loads(data[20 : 20 + size]), data[28 + size :]


def numbers(tree: dict, store: bytes, at: int) -> np.ndarray:
    told = tree["accessors"][at]
    view = tree["bufferViews"][told["bufferView"]]
    kind = {5123: "<u2", 5125: "<u4", 5126: "<f4"}[told["componentType"]]
    wide = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}[told["type"]]
    assert view["byteOffset"] % 4 == 0
    found = np.frombuffer(store, kind, told["count"] * wide, view["byteOffset"]).reshape(-1, wide)
    if "min" in told:
        assert np.allclose(found.min(axis=0), told["min"])
        assert np.allclose(found.max(axis=0), told["max"])
    return found


def read_glb(path: Path) -> Shape:
    tree, store = glb_parts(path)
    points, faces, names, first = [], [], [], 0
    for node in tree["scenes"][0]["nodes"]:
        node = tree["nodes"][node]
        names.append(node["name"])
        for part in tree["meshes"][node["mesh"]]["primitives"]:
            points.append(numbers(tree, store, part["attributes"]["POSITION"]))
            faces.append(numbers(tree, store, part["indices"]).reshape(-1, 3).astype(int) + first)
            first += len(points[-1])
    return Shape(np.concatenate(points).astype(float), np.concatenate(faces), names=names)


def read_obj(path: Path) -> Shape:
    points, faces, names, colours = [], [], [], []
    for words in map(str.split, path.read_text(encoding="utf-8").splitlines()):
        if words[:1] == ["v"]:
            points.append([float(side) for side in words[1:4]])
            colours.append([float(side) for side in words[4:7]])
        elif words[:1] == ["f"]:
            faces.append([int(word.split("/")[0]) - 1 for word in words[1:]])
        elif words[:1] == ["o"]:
            names.append(words[1])
    return Shape(np.array(points), np.array(faces), np.array(colours) if colours and colours[0] else None, names)


def read_3mf(path: Path) -> Shape:
    with zipfile.ZipFile(path) as package:
        assert package.testzip() is None
        assert {"[Content_Types].xml", "_rels/.rels", "3D/3dmodel.model"} <= set(package.namelist())
        root = ElementTree.fromstring(package.read("3D/3dmodel.model"))
    assert root.get("unit") == "millimeter"
    points, faces, names, first = [], [], [], 0
    for thing in root.iter(f"{CORE}object"):
        mesh = thing.find(f"{CORE}mesh")
        if mesh is None:
            continue
        names.append(thing.get("name"))
        here = [[float(corner.get(side)) for side in "xyz"] for corner in mesh.iter(f"{CORE}vertex")]
        assert len({tuple(point) for point in here}) == len(here), "points that lie on each other part the faces"
        points += here
        faces += [[int(face.get(f"v{at}")) + first for at in (1, 2, 3)] for face in mesh.iter(f"{CORE}triangle")]
        first = len(points)
    # What stands on the plate is there.
    ids = {thing.get("id") for thing in root.iter(f"{CORE}object")}
    assert all(item.get("objectid") in ids for item in root.iter(f"{CORE}item"))
    return Shape(np.array(points), np.array(faces), names=names)


READERS = {"stl": read_stl, "ply": read_ply, "glb": read_glb, "obj": read_obj, "3mf": read_3mf}


class Bodies(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.held = tempfile.TemporaryDirectory()
        cls.room = Path(KEEP) if KEEP else Path(cls.held.name)
        cls.room.mkdir(exist_ok=True)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.held.cleanup()

    def run_it(self, path: Path, ending: str) -> subprocess.CompletedProcess[str]:
        command = [str(self.program), str(path), str(self.room / "made" / path.suffix[1:]), "--to", ending, "--overwrite"]
        done = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        return done

    def convert(self, path: Path, ending: str) -> tuple[Path, str]:
        done = self.run_it(path, ending)
        self.assertEqual(done.returncode, 0, done.stderr)
        folder = self.room / "made" / path.suffix[1:]
        single = folder / f"{path.stem}.{ending}"
        return (folder / path.stem / f"{path.stem}.{ending}" if (folder / path.stem).is_dir() and ending == "obj" else single), done.stderr + done.stdout

    def write(self, name: str, data: bytes | str) -> Path:
        path = self.room / name
        path.write_bytes(data.encode() if isinstance(data, str) else data)
        return path

    def test_every_kind_becomes_every_other_in_its_size(self) -> None:
        plain = self.write("wedge.stl", stl(wedge()))
        first = {"stl": plain}
        for ending in ("ply", "glb", "obj", "3mf"):
            first[ending] = self.convert(plain, ending)[0]
        for came, path in first.items():
            for ending in first:
                if ending == came:
                    continue
                with self.subTest(f"{came} to {ending}"):
                    made, _ = self.convert(path, ending)
                    shape = READERS[ending](made)
                    # A GLB counts metres and has its height in y; the others stay as they are.
                    is_metres = ending == "glb" and came in ("stl", "3mf")
                    is_large = came == "glb" and ending in ("stl", "3mf")
                    from_glb = came == "glb"
                    base = SIDES / 1000 if (from_glb and not is_large) or is_metres else SIDES
                    is_lying = (ending == "glb" and came != "obj") or (from_glb and ending == "obj")
                    wanted = base[[0, 2, 1]] if is_lying else base
                    if came == "obj" and ending == "glb":
                        wanted = SIDES
                    np.testing.assert_allclose(shape.size(), wanted, rtol=1e-5)
                    self.assertAlmostEqual(shape.volume() / np.prod(wanted) * 6 / 5, 1, places=4)
                    self.assertEqual(len(shape.faces), 10)
                    self.assertTrue(shape.is_closed())

    def test_a_dressed_body_keeps_its_looks(self) -> None:
        skin = Image.new("RGB", (64, 64), (200, 30, 30))
        skin.paste((30, 60, 200), (32, 0, 64, 64))
        held = io.BytesIO()
        skin.save(held, "PNG")
        self.write("my skin.png", held.getvalue())
        self.write("dressed.mtl", "newmtl cloth\nKd 1 1 1\nmap_Kd -s 1 1 1 my skin.png\n\nnewmtl steel blue\nKd 0.2 0.4 0.8\nd 1\n")
        dressed = self.write(
            "dressed.obj",
            "mtllib dressed.mtl\no Front\nv 0 0 0\nv 2 0 0\nv 2 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nvn 0 0 1\nusemtl cloth\n"
            "f 1/1/1 2/2/1 3/3/1 4/4/1\no Back side\nv 0 0 -1\nv 2 0 -1\nv 2 1 -1\nv 0 1 -1\nusemtl steel blue\nf 8 7 6 5\n",
        )
        made, _ = self.convert(dressed, "glb")
        tree, store = glb_parts(made)
        self.assertEqual([look["name"] for look in tree["materials"]], ["cloth", "steel blue"])
        self.assertEqual([node["name"] for node in tree["nodes"]], ["Front", "Back side"])
        blue = tree["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"]
        np.testing.assert_allclose(blue, [0.0331, 0.1329, 0.6038, 1], atol=1e-3)
        view = tree["bufferViews"][tree["images"][0]["bufferView"]]
        self.assertEqual(store[view["byteOffset"] :][: view["byteLength"]], held.getvalue())
        places = numbers(tree, store, tree["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"])
        points = numbers(tree, store, tree["meshes"][0]["primitives"][0]["attributes"]["POSITION"])
        np.testing.assert_allclose(places, np.stack([points[:, 0] / 2, 1 - points[:, 1]], 1), atol=1e-6)

        back, _ = self.convert(made, "obj")
        self.assertEqual(sorted(path.name for path in back.parent.iterdir()), ["dressed-1.png", "dressed.mtl", "dressed.obj"])
        self.assertEqual((back.parent / "dressed-1.png").read_bytes(), held.getvalue())
        self.assertIn("map_Kd dressed-1.png", (back.parent / "dressed.mtl").read_text())

        packed, _ = self.convert(made, "3mf")
        with zipfile.ZipFile(packed) as package:
            model = package.read("3D/3dmodel.model").decode()
            self.assertEqual(package.read("3D/Textures/1.png"), held.getvalue())
        self.assertIn('displaycolor="#3366CCFF"', model)
        self.assertIn("Back side", model)
        again, _ = self.convert(packed, "glb")
        tree, store = glb_parts(again)
        self.assertEqual(len(tree["images"]), 1)

        cloud, told = self.convert(made, "ply")
        self.assertIn("pictures on the surface left out", told + (cloud.parent / "dressed.ply").name)
        shape = read_ply(cloud)
        left = shape.colours[(shape.points[:, 0] == 0) & (shape.points[:, 1] == 0)]
        self.assertIn([51, 102, 204], shape.colours.tolist())
        self.assertGreater(len(left), 0)

    def test_colours_of_points_go_round(self) -> None:
        colours = "\n".join(f"v {x} {y} {z} {r} {g} {b}" for (x, y, z), (r, g, b) in zip(
            wedge().points, [(1, 0, 0), (0, 1, 0), (0, 0, 1), (1, 1, 0), (0, 1, 1), (1, 0, 1), (0.2, 0.2, 0.2)], strict=True))
        faces = "\n".join("f " + " ".join(str(corner + 1) for corner in face) for face in wedge().faces)
        path = self.write("tones.obj", f"o tones\n{colours}\n{faces}\n")
        wanted = {(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0), (0, 255, 255), (255, 0, 255), (51, 51, 51)}
        for step in ("ply", "glb", "3mf", "ply", "obj"):
            path, _ = self.convert(path, step)
            if step == "ply":
                self.assertEqual({tuple(colour) for colour in read_ply(path).colours.tolist()}, wanted, path)
        found = np.round(read_obj(path).colours * 255).astype(int)
        self.assertEqual({tuple(colour) for colour in found.tolist()}, wanted)
        _, told = self.convert(path, "stl")
        self.assertIn("1 losses", told)

    def test_a_scene_with_its_files_beside_it(self) -> None:
        shape = wedge()
        self.write("the data.bin", shape.points.astype("<f4").tobytes() + shape.faces.astype("<u2").tobytes())
        scene = {
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"children": [1], "scale": [2, 2, 2]}, {"mesh": 0, "translation": [1, 0, 0], "name": "inner"}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 7, "type": "VEC3"},
                          {"bufferView": 1, "componentType": 5123, "count": 30, "type": "SCALAR"}],
            "bufferViews": [{"buffer": 0, "byteLength": 84}, {"buffer": 0, "byteOffset": 84, "byteLength": 60}],
            "buffers": [{"uri": "the%20data.bin", "byteLength": 144}],
        }
        path = self.write("scene.gltf", json.dumps(scene))
        made, _ = self.convert(path, "glb")
        found = read_glb(made)
        np.testing.assert_allclose(found.size(), SIDES * 2, rtol=1e-5)
        self.assertAlmostEqual(found.points[:, 0].min(), 2, places=4)
        self.assertAlmostEqual(found.volume() / VOLUME, 8, places=4)
        (self.room / "the data.bin").rename(self.room / "gone.bin")
        done = self.run_it(path, "glb")
        self.assertEqual(done.returncode, 1)
        self.assertIn("the%20data.bin is not beside it", done.stderr)
        scene["buffers"][0]["uri"] = "../../secret.bin"
        self.assertEqual(self.run_it(self.write("scene.gltf", json.dumps(scene)), "glb").returncode, 1)

    def test_a_body_becomes_a_picture(self) -> None:
        path = self.write("ball.stl", stl(ball(60)))
        for ending in ("png", "jpg", "webp"):
            with self.subTest(ending):
                made, _ = self.convert(path, ending)
                with Image.open(made) as picture:
                    self.assertEqual(max(picture.size), 2000)
                    dots = np.asarray(picture.convert("RGBA")).astype(int)
                if ending != "jpg":
                    self.assertEqual(dots[0, 0, 3], 0)
                middle = dots[900:1100, 900:1100, :3]
                # A round body has no edges: no dot differs much from the one beside it.
                self.assertLess(np.abs(np.diff(middle, axis=1)).max(), 6)
                self.assertGreater(middle.mean(), 120)

    def test_a_body_turns_once_in_a_video(self) -> None:
        path = self.write("wedge.stl", stl(wedge()))
        for ending in ("mp4", "webm"):
            with self.subTest(ending):
                made, _ = self.convert(path, ending)
                film = cv2.VideoCapture(str(made))
                pictures = []
                while (found := film.read())[0]:
                    pictures.append(found[1].astype(int))
                film.release()
                self.assertEqual(len(pictures), 240)
                self.assertEqual(max(pictures[0].shape), 1080)
                self.assertGreater(pictures[0][0, 0].min(), 250)
                step = [np.abs(one - other).mean() for one, other in zip(pictures, pictures[1:] + pictures[:1])]
                # It goes on without a jump, from its last picture to its first too, and it does turn.
                self.assertLess(max(step), 4 * float(np.median(step)) + 1)
                self.assertGreater(np.abs(pictures[0] - pictures[60]).mean(), 3)

    def test_what_is_broken_is_told(self) -> None:
        whole = self.convert(self.write("sound.stl", stl(wedge())), "glb")[0].read_bytes()
        files = {
            "cut.glb": whole[:-40],
            "empty.ply": b"ply\nformat ascii 1.0\nelement vertex 0\nproperty float x\nend_header\n",
            "many.ply": b"ply\nformat binary_little_endian 1.0\nelement vertex 4000000000\nproperty float x\nproperty float y\nproperty float z\nend_header\n1234",
            "cloud.ply": b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n1 2 3\n",
            "wrong.obj": b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 9\n",
            "nowhere.obj": b"v 0 0 0\nv nan 0 0\nv 0 1 0\nf 1 2 3\n",
        }
        for name, data in files.items():
            with self.subTest(name):
                done = self.run_it(self.write(name, data), "stl")
                self.assertEqual(done.returncode, 1, done.stdout)
                self.assertRegex(done.stderr, re.compile("damaged|not supported|surface|has no"))

    def test_a_large_body_is_done_at_once(self) -> None:
        path = self.write("large.stl", stl_of(ball(500)))
        made, _ = self.convert(path, "3mf")
        self.assertTrue(made.stat().st_size < path.stat().st_size)
        self.assertEqual(len(read_3mf(made).faces), len(ball(500).faces))


def ball(fine: int) -> Shape:
    """So many steps from one end to the other, twice as many around."""
    down, turn = np.meshgrid(np.linspace(0, np.pi, fine + 1), np.linspace(0, 2 * np.pi, 2 * fine, endpoint=False), indexing="ij")
    points = np.stack([np.sin(down) * np.cos(turn), np.sin(down) * np.sin(turn), np.cos(down)], -1).reshape(-1, 3) * 25
    points[: 2 * fine] = [0, 0, 25]
    points[-2 * fine :] = [0, 0, -25]
    here = np.arange(fine * 2 * fine).reshape(fine, 2 * fine)
    right = np.roll(here, -1, axis=1)
    low, beside = here + 2 * fine, right + 2 * fine
    faces = np.concatenate([np.stack([here[1:], low[1:], right[1:]], -1).reshape(-1, 3), np.stack([right[:-1], low[:-1], beside[:-1]], -1).reshape(-1, 3)])
    return Shape(points, faces)


def stl_of(shape: Shape) -> bytes:
    faces = np.zeros(len(shape.faces), np.dtype([("way", "<f4", 3), ("at", "<f4", (3, 3)), ("mark", "<u2")]))
    faces["at"] = shape.corners
    return bytes(80) + struct.pack("<I", len(faces)) + faces.tobytes()


if __name__ == "__main__":
    unittest.main()
