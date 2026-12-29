"""Maps go from one kind into another without losing a place, become tables, and tables with places become maps."""

from __future__ import annotations

import csv
import json
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from xml.etree import ElementTree

import openpyxl

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

GPX = {"g": "http://www.topografix.com/GPX/1/1"}
KML = {"k": "http://www.opengis.net/kml/2.2", "gx": "http://www.google.com/kml/ext/2.2"}

# As a watch writes it: a pulse with every point.
TRACK = """<?xml version="1.0" encoding="UTF-8"?>
<gpx creator="A watch" version="1.1" xmlns="http://www.topografix.com/GPX/1/1" xmlns:t="http://www.garmin.com/xmlschemas/TrackPointExtension/v1">
  <metadata><name>Sabah koşusu &amp; çay</name><author><name>nobody</name></author><time>2024-05-01T05:00:00Z</time></metadata>
  <wpt lat="41.008238" lon="28.978359"><ele>39.5</ele><name>Çeşme</name><desc>soğuk su</desc><sym>Drinking Water</sym></wpt>
  <rte><name>Plan</name><rtept lat="41.1" lon="28.9"/><rtept lat="41.2" lon="28.8"/></rte>
  <trk><name>Koşu</name><type>running</type>
    <trkseg>
      <trkpt lat="41.0000001" lon="28.9999999"><ele>10.25</ele><time>2024-05-01T05:00:00Z</time><extensions><t:TrackPointExtension><t:hr>140</t:hr></t:TrackPointExtension></extensions></trkpt>
      <trkpt lat="41.001" lon="29.001"><ele>11</ele><time>2024-05-01T05:00:05Z</time></trkpt>
    </trkseg>
    <trkseg>
      <trkpt lat="41.002" lon="29.002"><ele>12</ele><time>2024-05-01T05:10:00Z</time></trkpt>
      <trkpt lat="41.003" lon="29.003"><ele>-0.5</ele><time>2024-05-01T05:10:05Z</time></trkpt>
    </trkseg>
  </trk>
</gpx>
"""

# As Google Earth writes it, with folders, looks and an area that has a hole.
EARTH = """<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2"><Document><name>Gezi</name>
<Style id="a"><IconStyle><scale>1.1</scale></IconStyle></Style>
<Folder><name>Yerler</name>
<Placemark><name>Kule</name><description><![CDATA[<b>eski</b> kule]]></description><styleUrl>#a</styleUrl>
<ExtendedData><Data name="yıl"><value>1348</value></Data></ExtendedData><Point><coordinates> 28.974167,41.025556,35 </coordinates></Point></Placemark>
<Placemark><name>Park</name><Polygon><outerBoundaryIs><LinearRing><coordinates>
0,0 4,0 4,4 0,0
</coordinates></LinearRing></outerBoundaryIs><innerBoundaryIs><LinearRing><coordinates>1,1 2,1 2,2 1,1</coordinates></LinearRing></innerBoundaryIs></Polygon></Placemark>
</Folder></Document></kml>
"""


class Maps(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)
        self.track, self.earth = self.room / "run.gpx", self.room / "trip.kml"
        self.track.write_text(TRACK, "utf-8")
        self.earth.write_text(EARTH, "utf-8")

    def run_program(self, *said: object) -> subprocess.CompletedProcess[str]:
        run = subprocess.run([self.program, *map(str, said)], capture_output=True, encoding="utf-8", errors="replace", timeout=HANGS_AFTER)
        self.assertNotEqual(run.returncode, PANIC, run.stderr)
        return run

    def convert(self, source: Path, to: str) -> Path:
        out = self.room / f"out{len(list(self.room.iterdir()))}"
        run = self.run_program(source, out, "--to", to)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.told = run.stdout + run.stderr
        made = list(out.iterdir())
        self.assertEqual(len(made), 1, made)
        return made[0]

    def ways(self, path: Path) -> list[list[tuple[str, ...]]]:
        """Every part of a GPX way with its numbers as they are written."""
        root = ElementTree.parse(path).getroot()
        of = lambda point: (point.get("lat"), point.get("lon"), point.findtext("g:ele", None, GPX), point.findtext("g:time", None, GPX))  # noqa: E731
        return [[of(point) for point in part.findall("g:trkpt", GPX)] for part in root.findall("g:trk/g:trkseg", GPX)]

    def test_a_track_keeps_every_point_through_every_kind(self) -> None:
        first = self.ways(self.track)
        for kind in ("kml", "kmz", "geojson"):
            with self.subTest(kind):
                made = self.convert(self.track, kind)
                self.assertIn("values of sensors, such as the heart rate, are not in it", self.told)
                back = self.convert(made, "gpx")
                numbers = lambda ways: [[(*map(float, point[:3]), point[3]) for point in part] for part in ways]  # noqa: E731
                self.assertEqual(numbers(self.ways(back)), numbers(first))
                root = ElementTree.parse(back).getroot()
                self.assertEqual(root.findtext("g:metadata/g:name", None, GPX), "Sabah koşusu & çay")
                self.assertEqual((root.findtext("g:wpt/g:name", None, GPX), root.findtext("g:wpt/g:desc", None, GPX)), ("Çeşme", "soğuk su"))
                self.assertEqual(root.findtext("g:trk/g:name", None, GPX), "Koşu")

    def test_other_programs_find_what_is_in_it(self) -> None:
        told = json.loads(self.convert(self.track, "geojson").read_text("utf-8"))
        kinds = [one["geometry"]["type"] for one in told["features"]]
        self.assertEqual(kinds, ["Point", "LineString", "MultiLineString"])
        self.assertEqual(told["features"][0]["geometry"]["coordinates"], [28.978359, 41.008238, 39.5])
        self.assertEqual(told["features"][2]["properties"]["coordTimes"][1][0], "2024-05-01T05:10:00Z")
        with zipfile.ZipFile(self.convert(self.track, "kmz")) as packed:
            root = ElementTree.fromstring(packed.read("doc.kml"))
        self.assertEqual(len(root.findall(".//gx:Track", KML)), 2)
        self.assertEqual(root.findtext(".//gx:coord", None, KML), "28.9999999 41.0000001 10.25")

    def test_a_map_of_places_and_areas(self) -> None:
        told = json.loads(self.convert(self.earth, "geojson").read_text("utf-8"))
        self.assertIn("colours and signs of the map are not in it", self.told)
        tower, park = told["features"]
        self.assertEqual(tower["properties"], {"name": "Kule", "description": "<b>eski</b> kule", "yıl": 1348})
        self.assertEqual(park["geometry"], {"type": "Polygon", "coordinates": [[[0, 0], [4, 0], [4, 4], [0, 0]], [[1, 1], [2, 1], [2, 2], [1, 1]]]})
        self.assertEqual(told["name"], "Gezi")
        self.convert(self.earth, "gpx")
        self.assertIn("areas became the lines around them", self.told)
        self.assertIn("values that such a file has no place for are not in it", self.told)

    def test_maps_become_tables(self) -> None:
        book = openpyxl.load_workbook(self.convert(self.track, "xlsx"))
        self.assertEqual(book.sheetnames, ["Places", "Tracks"])
        places, tracks = ([[cell.value for cell in row] for row in sheet.rows] for sheet in book)
        self.assertEqual(places[0], ["Name", "Description", "Latitude", "Longitude", "Elevation", "Time", "symbol"])
        self.assertEqual(places[1], ["Çeşme", "soğuk su", 41.008238, 28.978359, 39.5, None, "Drinking Water"])
        self.assertEqual(tracks[1], ["Plan", 1, 41.1, 28.9, None, None])
        self.assertIn(["Koşu", 2, 41.003, 29.003, -0.5, "2024-05-01T05:10:05Z"], tracks)
        self.assertEqual(len(tracks), 7)

    def test_tables_with_places_become_maps(self) -> None:
        shops = self.room / "shops.csv"
        with shops.open("w", encoding="utf-8-sig", newline="") as file:
            csv.writer(file, delimiter=";").writerows([["Ad", "Enlem", "Boylam", "Telefon"], ["Şube 1", "41,0082376", "28,9783589", "0555 000 00 01"], ["Şube 2", "39° 55' 0\" N", "32° 51' 0\" E", ""], ["Depo", "", "", ""]])
        told = json.loads(self.convert(shops, "geojson").read_text("utf-8"))
        self.assertIn("rows without a location are not in it", self.told)
        self.assertEqual([one["geometry"]["coordinates"] for one in told["features"]], [[28.9783589, 41.0082376], [32.85, 39.916666666666664]])
        self.assertEqual(told["features"][0]["properties"], {"name": "Şube 1", "Telefon": "0555 000 00 01"})
        book = self.convert(self.track, "xlsx")
        back = self.convert(book, "gpx")
        numbers = lambda ways: [[(*map(float, point[:3]), point[3]) for point in part] for part in ways]  # noqa: E731
        # A way that was only planned is one of the tracks now.
        self.assertEqual(numbers(self.ways(back)[1:]), numbers(self.ways(self.track)))

    def test_only_tables_with_places_are_offered_as_maps(self) -> None:
        offered = lambda path: self.run_program(path, self.room / "no", "--to", "exe").stderr.split("can become")[-1]  # noqa: E731
        plain, places = self.room / "plain.csv", self.room / "places.csv"
        plain.write_text("Name,Price\ntea,3\n", "utf-8")
        places.write_text("name,lat,lng\nhere,1,2\n", "utf-8")
        self.assertNotIn("kml", offered(plain))
        self.assertIn("kml", offered(places))
        self.assertIn("gpx", offered(self.earth))
        run = self.run_program(plain, self.room / "no", "--to", "kml")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("place", run.stderr)

    def test_a_map_is_known_by_what_is_in_it(self) -> None:
        for name in ("map.txt", "map.xml", "map.dat"):
            with self.subTest(name):
                other = self.room / name
                other.write_text(TRACK, "utf-8")
                self.assertEqual(self.convert(other, "kml").suffix, ".kml")
        other = self.convert(self.track, "geojson")
        plain = other.rename(other.with_suffix(".json"))
        self.assertEqual(self.convert(plain, "gpx").suffix, ".gpx")
        self.assertIn("Koşu", self.convert(plain, "yaml").read_text("utf-8"))

    def test_broken_maps_are_told(self) -> None:
        for name, text in {"cut.gpx": TRACK[: len(TRACK) // 2], "none.gpx": '<gpx version="1.1"></gpx>', "none.geojson": '{"type": "FeatureCollection", "features": []}', "cut.geojson": '{"type": "FeatureCollection", "feat'}.items():
            with self.subTest(name):
                path, out = self.room / name, self.room / f"of {name}"
                path.write_text(text, "utf-8")
                run = self.run_program(path, out, "--to", "kml")
                self.assertNotEqual(run.returncode, 0)
                self.assertFalse(out.exists() and list(out.iterdir()))


if __name__ == "__main__":
    unittest.main()
