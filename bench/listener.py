"""Documents that name something on a server, and a server on this computer that hears who asks for it."""

from __future__ import annotations

import http.server
import threading
import unittest
from pathlib import Path

import docx
import pymupdf
from docx.oxml import OxmlElement
from docx.oxml.ns import qn

KINDS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"


def server(test: unittest.TestCase) -> tuple[str, list[str]]:
    """Its address, and a list that gets what was asked of it."""
    asked: list[str] = []

    class Listener(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            asked.append(f"{self.command} {self.path}")
            self.send_error(404)

        do_HEAD = do_OPTIONS = do_PROPFIND = do_GET

        def log_message(self, *_: object) -> None:
            pass

    heard = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Listener)
    test.addCleanup(heard.server_close)
    test.addCleanup(heard.shutdown)
    threading.Thread(target=heard.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{heard.server_port}", asked


def document(path: Path, address: str) -> Path:
    """With a picture, a template and a field that lie on the server, and a link that nobody clicks."""
    made = docx.Document()
    dot = path.with_name("dot.png")
    pymupdf.Pixmap(pymupdf.csRGB, (0, 0, 8, 8), False).save(dot)
    run = made.add_paragraph("text").add_run()
    run.add_picture(str(dot))
    dot.unlink()
    blip = run._r.find(".//" + qn("a:blip"))
    del blip.attrib[qn("r:embed")]
    blip.set(qn("r:link"), made.part.relate_to(f"{address}/picture.png", KINDS + "image", is_external=True))
    for word in (f'INCLUDEPICTURE "{address}/field.png" \\d', f'HYPERLINK "{address}/link"'):
        paragraph = made.add_paragraph()
        for kind in ("begin", word, "separate", "shown", "end"):
            run = paragraph.add_run("shown" if kind == "shown" else "")
            if kind in ("begin", "separate", "end"):
                sign = OxmlElement("w:fldChar")
                sign.set(qn("w:fldCharType"), kind)
                run._r.append(sign)
            elif kind == word:
                field = OxmlElement("w:instrText")
                field.text = word
                run._r.append(field)
    settings = made.settings.element
    template = OxmlElement("w:attachedTemplate")
    template.set(qn("r:id"), made.part._settings_part.relate_to(f"{address}/template.dotm", KINDS + "attachedTemplate", is_external=True))
    settings.insert(0, template)
    made.save(path)
    return path
