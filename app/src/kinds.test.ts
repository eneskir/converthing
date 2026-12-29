import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import * as de from "./languages/de.ts";
import * as en from "./languages/en.ts";
import * as es from "./languages/es.ts";
import * as fr from "./languages/fr.ts";
import * as pt from "./languages/pt.ts";
import * as tr from "./languages/tr.ts";
import * as zh from "./languages/zh.ts";
import { FAMILIES } from "./rows.ts";
import { LARGE, SIGNS } from "./signs.ts";

const LANGUAGES = { de, en, es, fr, pt, tr, zh };

/** Kinds that are on their way to the converter: the first ending and the family of each. */
const EXPECTED = {
  document: ["url", "srt", "vtt", "ass", "sub", "sbv"],
  design: ["ase", "aco", "act", "gpl", "css", "ttf", "otf", "woff", "woff2"],
};

const source = readFileSync(new URL("../../core/src/kind.rs", import.meta.url), "utf8");
const table = /^kinds! [{]\r?$([\s\S]*?)^[}]/m.exec(source)![1]!;
const lines = table.split("\n").filter((line) => line.trim() !== "");
const known = [...table.matchAll(/^ +\w+ (\w+) "[^"]*" \["([^"]+)"/gm)].map(([, family, ending]) => ({ family: family!.toLowerCase(), ending: ending! }));
const expected = Object.entries(EXPECTED).flatMap(([family, endings]) => endings.map((ending) => ({ family, ending })));
const kinds = [...known, ...expected];

test("every line of the table of kinds is read", () => {
  assert.ok(known.length > 60);
  assert.equal(known.length, lines.length);
});

test("every kind has a family with a sign and a name for several of it", () => {
  for (const family of new Set(kinds.map((kind) => kind.family))) {
    assert.ok(family in SIGNS && family in LARGE, `no sign: ${family}`);
    // Nothing is made of a program, so there is no choice for several.
    if (family === "program") continue;
    assert.ok((FAMILIES as readonly string[]).includes(family), `no group: ${family}`);
    for (const [name, { words }] of Object.entries(LANGUAGES)) assert.ok(family in words.kinds, `${name}: no name for ${family}`);
  }
});

test("every kind is said in every language to be good for something", () => {
  const endings = new Set(kinds.map((kind) => kind.ending));
  for (const [name, { words }] of Object.entries(LANGUAGES)) {
    assert.deepEqual([...endings].filter((ending) => !words.purpose[ending]), [], `${name}: no purpose`);
    assert.deepEqual(Object.keys(words.purpose).filter((ending) => ending !== "folder" && !endings.has(ending)), [], `${name}: no such kind`);
  }
});
