import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import * as de from "./languages/de.ts";
import { SENTENCES, words as english } from "./languages/en.ts";
import * as es from "./languages/es.ts";
import * as fr from "./languages/fr.ts";
import * as pt from "./languages/pt.ts";
import * as tr from "./languages/tr.ts";
import * as zh from "./languages/zh.ts";
import { translator } from "./losses.ts";

const OTHERS = { de, es, fr, pt, tr, zh };
const FOLDERS = ["core", "shell"].map((name) => new URL(`../../${name}/src/`, import.meta.url));
const inside = (folder: URL) => readdirSync(folder, { recursive: true, encoding: "utf8" }).filter((name) => name.endsWith(".rs"))
  .map((name) => new URL(name.replaceAll(String.fromCharCode(92), "/"), folder));
const code = FOLDERS.flatMap(inside).map((file) => readFileSync(file, "utf8")).join("\n");
const said = new Set([...code.matchAll(/"([^"\n]*)"/g)].map((found) => found[1]!.replace(/[{][^}]*[}]/g, "{}")));

test("every sentence is one that the converter says", () => {
  assert.ok(said.size > 500);
  assert.deepEqual(SENTENCES.filter((sentence) => !said.has(sentence)), []);
});

test("in every language each has its own parts and is found again", () => {
  for (const [name, { losses, words }] of Object.entries(OTHERS)) {
    const tell = translator(losses, words.times);
    for (const [sentence, other] of Object.entries(losses)) {
      const parts = sentence.split("{}").length - 1;
      if (!sentence.startsWith("gradient of {}")) assert.equal(other.split("{}").length - 1, parts, `${name}: ${sentence}`);
      let place = 0;
      const filled = (text: string) => { place = 0; return text.replaceAll("{}", () => `<${(place += 1)}>`); };
      assert.equal(tell(filled(sentence)), filled(other), name);
    }
  }
});

test("no language leaves words of the window in English", () => {
  // Written alike in both.
  const alike = new Set(["Dimensions", "min", "h", "s", "Start", "Format", "Prompt", "Copyright", "Album", "Cover", "Original", "Date", "Dates", "Document", "Signature", "Description", "Personal", "Program", "mono", "stereo", "Data Matrix", "System", "Video", "Scan", ...Object.values(english.marks)]);
  const texts = (value: unknown): string[] => {
    if (typeof value === "string") return [value];
    return value && typeof value === "object" ? Object.values(value).flatMap(texts) : [];
  };
  const told = new Set(texts(english));
  for (const [name, { words }] of Object.entries(OTHERS)) {
    assert.deepEqual(texts(words).filter((text) => told.has(text) && !alike.has(text)), [], name);
  }
});

test("how often is told too, and an unknown sentence stays as it is", () => {
  const tell = translator(tr.losses, tr.words.times);
  assert.equal(tell("overprint left out (12 times)"), "üst baskı (overprint) aktarılmadı (12 kez)");
  assert.equal(translator(es.losses, es.words.times)("overprint left out (12 times)"), "la sobreimpresión no se incluyó (12 veces)");
  assert.equal(tell("spot colour CutContour written as a mix of other colours"), "CutContour spot rengi başka renklerin karışımına çevrildi");
  assert.equal(tell("the colour space Lab left out"), "aktarılmadı: the colour space Lab");
  assert.equal(tell("something new"), "something new");
});
