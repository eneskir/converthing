"""Makes core/src/entities.bin: the names that HTML has for signs, as the module html.entities of Python knows them.

Usage: python -X utf8 bench/entities.py
"""
import zlib
from html.entities import html5
from pathlib import Path


def main() -> None:
    text = "\0".join(f"{name}\t{sign}" for name, sign in sorted(html5.items()))
    packed = zlib.compress(text.encode(), 9)
    (Path(__file__).resolve().parent.parent / "core" / "src" / "entities.bin").write_bytes(packed)
    print(len(html5), len(packed))


if __name__ == "__main__":
    main()
