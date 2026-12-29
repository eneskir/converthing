"""Takes still pictures out of videos made here whose every picture is known: at a time, the best one, one every few seconds, and
many on a sheet. Compares them with what was put into the video, in its colours, its shape and its lines.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import skimage
from PIL import Image
from scipy.ndimage import gaussian_filter
from skimage.color import deltaE_ciede2000, rgb2lab
from skimage.metrics import structural_similarity

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER, given  # noqa: E402
from test_converter import build  # noqa: E402

PHOTOS = Path(skimage.__file__).parent / "data"
RATE = 25
# As every program takes them that finds no better word in the file.
SMALL, LARGE = (640, 360), (1280, 720)
FINE = ["-c:v", "libx264", "-preset", "veryfast", "-crf", 6]
HDR = "HDR colours became ordinary ones"


def ffmpeg(*words, data=None):
    command = ["ffmpeg", "-v", "error", "-nostdin", "-y", *map(str, words)]
    run = subprocess.run(command, capture_output=True, timeout=HANGS_AFTER) if data is None else given(command, data)
    if run.returncode:
        raise AssertionError(run.stderr.decode()[-600:])
    return run.stdout


def photo(name, size, left=0.5):
    """Part of a photo that fills this size."""
    picture = Image.open(PHOTOS / name).convert("RGB")
    scale = max(size[0] / picture.width, size[1] / picture.height) * 1.02
    picture = picture.resize((round(picture.width * scale) + 1, round(picture.height * scale) + 1), Image.LANCZOS)
    x, y = round((picture.width - size[0]) * left), (picture.height - size[1]) // 2
    return np.asarray(picture.crop((x, y, x + size[0], y + size[1])))


def numbered(number, size=(320, 180)):
    """Eight squares that say in light and dark which picture it is."""
    picture = np.full((size[1], size[0], 3), 90, np.uint8)
    wide = size[0] // 8
    for bit in range(8):
        picture[20 : size[1] - 20, bit * wide + 4 : (bit + 1) * wide - 4] = 235 if number >> bit & 1 else 20
    return picture


def number_of(picture):
    picture = np.asarray(picture.convert("L").resize((320, 180), Image.BOX), float)
    return sum(1 << bit for bit in range(8) if picture[90, bit * 40 + 20] > 128)


def film(path, pictures, *words, rate=RATE):
    pictures = np.asarray(pictures, np.uint8)
    size = f"{pictures.shape[2]}x{pictures.shape[1]}"
    ffmpeg("-f", "rawvideo", "-pix_fmt", "rgb24", "-s", size, "-r", rate, "-i", "-", *words, path, data=pictures.tobytes())


def apart(one, other):
    """In CIEDE2000, where 1 is hardly seen."""
    return float(deltaE_ciede2000(rgb2lab(np.asarray(one)), rgb2lab(np.asarray(other))).mean())


def light(number):
    return np.where(number <= 0.04045, number / 12.92, ((number + 0.055) / 1.055) ** 2.4)


def as_hdr(picture, is_relative, sun=0.0):
    """The numbers of BT.2100 for a picture of a screen whose white is that of paper, with a much lighter disc in one corner."""
    bright = light(picture / 255) * 203
    if sun:
        y, x = np.mgrid[: picture.shape[0], : picture.shape[1]]
        disc = np.hypot(x - picture.shape[1] + 60, y - 60) < 30
        bright[disc] = sun
    wide = bright @ np.array([[0.6274, 0.3293, 0.0433], [0.0691, 0.9195, 0.0114], [0.0164, 0.0880, 0.8956]]).T
    if is_relative:
        shown = wide / 1000 @ [0.2627, 0.6780, 0.0593]
        scene = wide / 1000 * np.maximum(shown, 1e-6)[..., None] ** (-0.2 / 1.2)
        return np.where(scene <= 1 / 12, np.sqrt(3 * scene), 0.17883277 * np.log(np.maximum(12 * scene - 0.28466892, 1e-6)) + 0.55991073)
    part = (wide / 10000) ** (2610 / 16384)
    return ((3424 / 4096 + 2413 / 128 * part) / (1 + 2392 / 128 * part)) ** (2523 / 32)


class FramesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name)

    def run_it(self, source, *words):
        return subprocess.run([self.program, str(source), str(self.out), *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def still(self, source, *words, to="png"):
        run = self.run_it(source, "--to", to, "--overwrite", *words)
        self.assertEqual(run.returncode, 0, run.stderr)
        with Image.open(self.out / f"{source.stem}.{to}") as picture:
            return picture.convert("RGB"), run.stdout

    def test_the_picture_of_a_time_is_the_one_that_is_shown_then(self):
        plain = ["-c:v", "libx264", "-preset", "medium", "-crf", 18, "-pix_fmt", "yuv420p", "-g", 60]
        kinds = {
            "mp4": plain, "mov": plain, "mkv": plain, "ts": plain, "flv": plain,
            "webm": ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-crf", 20, "-b:v", 0, "-g", 60],
            "avi": ["-c:v", "mpeg4", "-q:v", 2, "-bf", 2, "-g", 50],
            "h264.avi": plain,
            "mpg": ["-c:v", "mpeg2video", "-q:v", 2, "-bf", 2],
            "wmv": ["-c:v", "wmv2", "-q:v", 2],
        }
        pictures = [numbered(number) for number in range(150)]
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(lambda kind: film(self.samples / f"count.{kind}", pictures, *kinds[kind]), kinds))
        wanted = {"0": 0, "0.03": 0, "0.041": 1, "2": 50, "2.99": 74, "0:03.5": 87, "5.96": 149, "5.99": 149}
        wrong = []
        for kind in kinds:
            for time, number in wanted.items():
                picture, told = self.still(self.samples / f"count.{kind}", "--at", time)
                if number_of(picture) != number:
                    wrong.append(f"{kind} at {time}: {number_of(picture)}, not {number}")
                self.assertIn(f"the one at 0:0{number * 10 // RATE / 10}", told)
        self.assertEqual(wrong, [])
        picture, told = self.still(self.samples / "count.mp4", "--at", "9")
        self.assertEqual(number_of(picture), 149)
        self.assertIn("the video ends before that moment, so its last picture is there", told)

    def test_pictures_that_stand_for_long_are_found(self):
        """One a second, then nothing new for half a minute, as in a film of a screen."""
        source = self.samples / "slow.mkv"
        film(source, [numbered(number) for number in range(8)], "-vf", "setpts='if(lt(N,4),N,N+30)/TB',settb=1/1000,setpts='if(lt(N,4),N,N+30)*1000'",
             "-fps_mode", "passthrough", *FINE, "-pix_fmt", "yuv420p", rate=1)
        for time, number in (("2.5", 2), ("20", 3), ("33.5", 3), ("34.2", 4), ("36", 6)):
            self.assertEqual(number_of(self.still(source, "--at", time)[0]), number, time)

    def test_every_marking_of_colours_gives_the_colours_back(self):
        small, large = photo("coffee.png", SMALL), photo("coffee.png", LARGE)
        ways = {
            "bt601": (small, "bt601", "tv", "smpte170m"), "bt709": (small, "bt709", "tv", "bt709"),
            "bt709-full": (large, "bt709", "pc", "bt709"), "bt601-full": (large, "bt601", "pc", "smpte170m"),
            # Nobody says how: a small video is taken for one of the older way, a large one for one of the newer.
            "unmarked-small": (small, "bt601", "tv", None), "unmarked-large": (large, "bt709", "tv", None),
        }
        for name, (picture, matrix, reach, mark) in ways.items():
            marks = f",setparams=colorspace={mark}:color_primaries=bt709:color_trc=bt709" if mark else ",setparams=colorspace=unknown"
            source = self.samples / f"{name}.mkv"
            film(source, [picture] * 5, "-vf", f"scale=out_color_matrix={matrix}:out_range={reach}:flags=accurate_rnd+full_chroma_int,format=yuv444p{marks}", *FINE)
            for to in ("png", "jpg", "webp", "avif", "tif", "bmp"):
                with self.subTest(source=name, to=to):
                    self.assertLess(apart(self.still(source, "--at", "0", to=to)[0], picture), 1.6)

    def test_brighter_colours_come_to_a_screen_as_they_were_meant(self):
        for name in ("astronaut.png", "coffee.png"):
            picture = photo(name, SMALL)
            for transfer, sun in (("smpte2084", 0), ("smpte2084", 1000), ("arib-std-b67", 0), ("arib-std-b67", 1000)):
                numbers = (np.clip(as_hdr(picture, transfer == "arib-std-b67", sun), 0, 1) * 65535).round().astype("<u2")
                source = self.samples / f"{name[:4]}-{transfer}-{sun}.mov"
                ffmpeg("-f", "rawvideo", "-pix_fmt", "rgb48le", "-s", "640x360", "-r", RATE, "-i", "-", "-vf",
                       "scale=out_color_matrix=bt2020:out_range=tv:flags=accurate_rnd+full_chroma_int,format=yuv420p10le,"
                       f"setparams=color_primaries=bt2020:color_trc={transfer}:colorspace=bt2020nc", "-c:v", "libx265", "-preset", "ultrafast", "-crf", 4,
                       "-x265-params", "log-level=none", "-tag:v", "hvc1", source, data=np.stack([numbers] * 3).tobytes())
                with self.subTest(source=source.name):
                    seen, told = self.still(source)
                    self.assertIn(HDR, told)
                    far = deltaE_ciede2000(rgb2lab(np.asarray(seen)), rgb2lab(picture))
                    self.assertLess(far[120:, :500].mean(), 2.5)
                    if sun:
                        self.assertGreater(np.asarray(seen)[60, 580].min(), 250)

    def test_wide_colours_of_telephones_keep_their_look(self):
        """The same colours, told as parts of wider lights (P3)."""
        picture = photo("astronaut.png", SMALL)
        lights = light(picture / 255) @ np.array([[0.8225, 0.1774, 0.0], [0.0332, 0.9669, 0.0], [0.0171, 0.0724, 0.9108]]).T
        wide = np.clip(np.where(lights <= 0.0031308, lights * 12.92, 1.055 * lights ** (1 / 2.4) - 0.055), 0, 1)
        source = self.samples / "wide.mov"
        film(source, [(wide * 255).round()] * 3, "-vf", "scale=out_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=yuv444p,"
             "setparams=color_primaries=smpte432:color_trc=bt709:colorspace=bt709", *FINE)
        self.assertLess(apart(self.still(source)[0], picture), 1.6)

    def test_it_stands_upright_and_its_dots_are_square(self):
        lying = self.samples / "lying.mp4"
        picture = photo("chelsea.png", SMALL)
        film(lying, [picture] * 5, *FINE, "-pix_fmt", "yuv420p", "-colorspace", "smpte170m")
        for turn in (90, 180, 270):
            source = self.samples / f"turned-{turn}.mov"
            ffmpeg("-display_rotation:v:0", turn, "-i", lying, "-c", "copy", source)
            self.assertLess(apart(self.still(source, "--at", "0.1")[0], np.rot90(picture, turn // 90)), 2, turn)
        for size, ratio, shown in (((720, 576), "64/45", (1024, 576)), ((720, 480), "8/9", (720, 540)), ((1440, 1080), "4/3", (1920, 1080))):
            source = self.samples / f"narrow-{size[0]}x{size[1]}.mkv"
            whole = photo("chelsea.png", shown)
            narrow = np.asarray(Image.fromarray(whole).resize(size, Image.LANCZOS))
            matrix = "bt709" if size[1] > 576 else "smpte170m"
            film(source, [narrow] * 3, "-vf", f"scale=out_color_matrix={matrix},format=yuv420p,setsar={ratio}", *FINE, "-colorspace", matrix)
            seen, _ = self.still(source)
            self.assertEqual(seen.size, shown)
            self.assertLess(apart(seen, whole), 2)

    def test_lines_of_two_moments_are_not_mixed(self):
        """Sixty moments a second, each a half of the lines, marked and not marked; and a film whose pictures lie across."""
        wide = Image.fromarray(photo("motorcycle_left.png", (1100, 480)))
        moments = [np.asarray(wide.crop((round(3.4 * number), 0, round(3.4 * number) + 720, 480))) for number in range(100)]

        def woven(first, second):
            whole = first.copy()
            whole[1::2] = second[1::2]
            return whole

        pairs = [woven(moments[at], moments[at + 1]) for at in range(0, 98, 2)]
        across = [moment for number in range(40) for moment in [moments[number * 2]] * (2 + number % 2)]
        told = [woven(across[at], across[at + 1]) for at in range(0, 98, 2)]
        mpeg = ["-vf", "setfield=tff,scale=interl=1:out_color_matrix=bt601,format=yuv420p", "-c:v", "mpeg2video", "-q:v", 2, "-flags", "+ilme+ildct", "-colorspace", "smpte170m"]
        plain = ["-vf", "scale=out_color_matrix=bt601,format=yuv420p", *FINE, "-colorspace", "smpte170m"]
        for name, pictures, words, least in (("marked", pairs, mpeg, 0.93), ("unmarked", pairs, plain, 0.93), ("film", told, mpeg, 0.95)):
            source = self.samples / f"{name}.mkv"
            film(source, pictures, *words, rate=30)
            for number in (20, 21, 22, 23, 24):
                with self.subTest(source=name, number=number):
                    seen = np.asarray(self.still(source, "--at", f"{(number + 0.5) / 30:.4f}")[0])
                    rights = moments[number * 2 : number * 2 + 2] if name != "film" else across[number * 2 - 1 : number * 2 + 3]
                    self.assertGreater(max(structural_similarity(seen, right, channel_axis=2) for right in rights), least)

    def test_the_best_picture_is_sharp_and_not_in_a_fade(self):
        """Black, a title, a fade, a blurred stretch, a sharp one, a dissolve, a blurred one, black."""
        one, other = photo("rocket.jpg", SMALL).astype(float), photo("motorcycle_left.png", SMALL).astype(float)
        soft = lambda picture, by: gaussian_filter(picture, (by, by, 0))
        title = np.zeros_like(one)
        title[170:190, 200:440] = 240
        black = np.zeros_like(one)
        stretches = [
            ("black", [black] * 30), ("title", [title] * 40), ("fade", [soft(one, 3) * part / 20 for part in range(20)]),
            ("soft", [soft(one, 3)] * 30), ("coming", [soft(one, 3 - part / 5) for part in range(15)]), ("sharp", [one] * 12),
            ("dissolve", [one * (1 - part / 20) + soft(other, 2.5) * part / 20 for part in range(20)]), ("soft", [soft(other, 2.5)] * 60), ("black", [black] * 20),
        ]
        names = [name for name, pictures in stretches for _ in pictures]
        noise = np.random.default_rng(5)
        pictures = [np.clip(picture + noise.normal(0, 1.5, one.shape), 0, 255) for _, stretch in stretches for picture in stretch]
        source = self.samples / "stretches.mp4"
        film(source, pictures, "-c:v", "libx264", "-crf", 20, "-pix_fmt", "yuv420p")
        _, told = self.still(source, to="jpg")
        second = float(told.partition("the one at 0:")[2].split()[0])
        self.assertEqual(names[round(second * RATE + 0.49)], "sharp", told)
        # The same far into a long video, which is not looked at as a whole.
        long = self.samples / "long.mp4"
        film(long, [*pictures[:70], *[soft(other, 3)] * 700, *[one] * 130, *[soft(other, 3)] * 300], "-c:v", "libx264", "-preset", "veryfast", "-crf", 20, "-pix_fmt", "yuv420p")
        _, told = self.still(long, to="jpg")
        second = float(told.partition("the one at 0:")[2].split()[0])
        self.assertTrue(770 <= second * RATE < 900, told)

    def test_one_every_few_seconds_goes_into_a_folder(self):
        source = self.samples / "steps.mp4"
        film(source, [numbered(number) for number in range(250)], *FINE, "-pix_fmt", "yuv420p")
        for every, numbers in (("2", range(0, 250, 50)), ("0.5", [round(step * 12.5 - 0.01) for step in range(20)]), ("4.5s", [0, 112, 225])):
            run = self.run_it(source, "--to", "jpg", "--every", every, "--overwrite")
            self.assertEqual(run.returncode, 0, run.stderr)
            folder = self.out / "steps"
            pictures = sorted(folder.iterdir(), key=lambda path: int(path.stem.split("-")[1]))
            self.assertEqual([path.name for path in pictures][: len(numbers)], [f"steps-{number + 1}.jpg" for number in range(len(numbers))])
            self.assertEqual([number_of(Image.open(path)) for path in pictures[: len(numbers)]], list(numbers), every)
        short = self.samples / "all.mp4"
        film(short, [numbered(number) for number in range(30)], *FINE, "-pix_fmt", "yuv420p")
        run = self.run_it(short, "--to", "webp", "--every", "0")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual([number_of(Image.open(self.out / "all" / f"all-{number + 1}.webp")) for number in range(30)], list(range(30)))
        self.assertFalse((self.out / "all" / "all-31.webp").exists())
        # A step as long as the video leaves one picture, and that is no folder.
        self.assertEqual(self.run_it(short, "--to", "png", "--every", "60").returncode, 0)
        self.assertEqual(number_of(Image.open(self.out / "all.png")), 0)

    def test_a_sheet_shows_all_of_the_video(self):
        source = self.samples / "sheet.mp4"
        film(source, [numbered(number, LARGE) for number in range(250)], *FINE, "-pix_fmt", "yuv420p")
        sheet, _ = self.still(source, "--sheet")
        light = np.asarray(sheet.convert("L"))
        self.assertTrue((light[:20] == 255).all() and (light[-20:] == 255).all())
        columns = np.flatnonzero(np.diff((light < 250).any(0).astype(int)) == 1).size
        self.assertEqual(columns, 3)
        self.assertLess(max(sheet.size), 2600)
        # As many as somebody wants, also where the last row is not full.
        sheet, _ = self.still(source, "--sheet=7")
        light = np.asarray(sheet.convert("L"))
        across = [np.flatnonzero(np.diff((part < 250).any(0).astype(int)) == 1).size for part in (light, light[-light.shape[0] // 4:])]
        self.assertEqual(across, [3, 1])
        tall = self.samples / "tall.mp4"
        film(tall, [photo("chelsea.png", (360, 640))] * 250, *FINE, "-pix_fmt", "yuv420p")
        sheet, _ = self.still(tall, "--sheet", to="jpg")
        self.assertGreater(sheet.width, sheet.height)

    def test_a_still_fits_a_size(self):
        source = self.samples / "fits.mp4"
        film(source, [photo("motorcycle_left.png", LARGE)] * 10, *FINE, "-pix_fmt", "yuv420p")
        for to in ("jpg", "webp", "avif", "png"):
            self.still(source, "--under", "60KB", to=to)
            weight = (self.out / f"fits.{to}").stat().st_size
            self.assertTrue(30_000 < weight <= 60_000, f"{to}: {weight}")

    def test_a_moment_is_only_a_picture(self):
        source = self.samples / "moment.mp4"
        film(source, [numbered(number) for number in range(30)], *FINE, "-pix_fmt", "yuv420p")
        run = self.run_it(source, "--to", "mkv", "--at", "1")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("a moment of a video becomes a picture, and Matroska video is none", run.stderr)
        # Without a kind it is a JPG, and a GIF of one moment stands still.
        self.assertEqual(self.run_it(source, "--at", "1").returncode, 0)
        self.assertEqual(number_of(Image.open(self.out / "moment.jpg")), 25)
        self.assertEqual(self.run_it(source, "--to", "gif", "--at", "1").returncode, 0)
        with Image.open(self.out / "moment.gif") as picture:
            self.assertFalse(getattr(picture, "is_animated", False))
        self.assertNotEqual(self.run_it(source, "--at", "later").returncode, 0)

    def test_photos_in_a_folder_do_not_bring_the_videos_along(self):
        folder = self.samples / "mixed"
        folder.mkdir()
        film(folder / "clip.mp4", [numbered(1)] * 5, *FINE, "-pix_fmt", "yuv420p")
        Image.fromarray(photo("coffee.png", SMALL)).save(folder / "photo.png")
        self.assertEqual(self.run_it(folder, "--to", "jpg").returncode, 0)
        self.assertEqual([path.name for path in self.out.iterdir()], ["photo.jpg"])
        self.assertEqual(self.run_it(folder, "--to", "jpg", "--at", "0", "--overwrite").returncode, 0)
        self.assertEqual(sorted(path.name for path in self.out.iterdir()), ["clip.jpg", "photo.jpg"])

    def test_broken_videos_are_refused(self):
        whole = self.samples / "whole.mp4"
        film(whole, [photo("coffee.png", SMALL)] * 60, *FINE, "-g", 5, "-pix_fmt", "yuv420p")
        data = whole.read_bytes()
        for name, bytes_ in (("cut", data[: len(data) // 2]), ("empty", data[:40])):
            source = self.samples / f"{name}.mp4"
            source.write_bytes(bytes_)
            run = self.run_it(source, "--to", "jpg")
            self.assertNotEqual(run.returncode, 0)
            self.assertNotIn("broke off", run.stderr)
        # One that lost its end but can be played shows what is left of it.
        ts = self.samples / "torn.ts"
        ffmpeg("-i", whole, "-c", "copy", ts)
        ts.write_bytes(ts.read_bytes()[: ts.stat().st_size * 2 // 3])
        self.assertLess(apart(self.still(ts)[0], photo("coffee.png", SMALL)), 3)


if __name__ == "__main__":
    unittest.main()
