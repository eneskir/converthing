import assert from "node:assert/strict";
import { test } from "node:test";

import { find } from "./finding.ts";
import * as de from "./languages/de.ts";
import * as en from "./languages/en.ts";
import * as es from "./languages/es.ts";
import * as fr from "./languages/fr.ts";
import * as pt from "./languages/pt.ts";
import * as tr from "./languages/tr.ts";
import * as zh from "./languages/zh.ts";

const ALL: Record<string, { words: en.Words }> = { de, en, es, fr, pt, tr, zh };
const listed = (words: en.Words) => [
  ...Object.values(words.jobs).map(({ told, also }) => ({ told, also })),
  ...["mp4", "mp3", "gif", "wav", "jpg", "avif"].map((ending) => ({ told: ending, note: words.purpose[ending] })),
];
const names = (typed: string, language: string) => find(typed, listed(ALL[language]!.words), language).found.map(({ told }) => told);

test("nothing typed finds everything", () => {
  assert.equal(names("  ", "tr").length, listed(tr.words).length);
});

test("a job is found by the beginning of any of its words, however it is written", () => {
  const { best, several, sheet, readable } = tr.words.jobs;
  assert.deepEqual(names("KARE", "tr"), [best.told, several.told, sheet.told]);
  assert.deepEqual(names("kareler sayfa", "tr"), [sheet.told]);
  assert.ok(names("ocr", "tr").includes(readable.told));
  assert.deepEqual(names("MP3", "tr"), ["mp3"]);
});

test("each job is found by its own name and by every other word for it, in each language", () => {
  for (const [name, { words }] of Object.entries(ALL)) {
    for (const { told, also } of Object.values(words.jobs)) {
      assert.equal(names(told, name)[0], told, name);
      for (const word of also.split(" ")) assert.ok(names(word, name).includes(told), `${name}: ${word}`);
    }
  }
});

test("what means nothing here is told and does not hide the rest", () => {
  const { found, unknown } = find("teleport mp3", listed(en.words), "en");
  assert.deepEqual([found.map(({ told }) => told), unknown], [["mp3"], ["teleport"]]);
  assert.deepEqual(find("teleport", listed(en.words), "en"), { found: [], unknown: ["teleport"] });
});

test("the name comes before what is said of it", () => {
  const list = [{ told: "wav", note: "for every gif player" }, { told: "gif", note: "" }];
  assert.deepEqual(find("gif", list, "en").found.map(({ told }) => told), ["gif", "wav"]);
});
