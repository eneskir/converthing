import assert from "node:assert/strict";
import { test } from "node:test";

import { hard, nameOfLanguage, nextHard, type Seen, type SeenWord, withFix } from "./scan.ts";

const word = (line: number, at: number, other: string | null = null): SeenWord => ({ line, word: at, text: `${line}${at}`, other, left: 0, width: 1, base: 1, size: 1, isBold: false, place: [0, 0, 1, 1] });
const page = (number: number, words: SeenWord[]) => ({ page: number, width: 595, height: 842, language: "en", family: "", words, rules: [] });
const seen: Seen = { languages: ["en"], pages: [page(0, [word(0, 0), word(0, 1, "x"), word(2, 0, "y")]), page(3, [word(1, 1, "z")])] };
const [one, two, three] = [{ page: 0, line: 0, word: 1 }, { page: 0, line: 2, word: 0 }, { page: 3, line: 1, word: 1 }];

test("the words that were hard to read are gone through once, from page to page", () => {
  assert.deepEqual(hard(seen, []), [one, two, three]);
  const fixes = withFix([], { ...one, text: "01" });
  assert.deepEqual(nextHard(seen, fixes, one), two);
  assert.deepEqual(nextHard(seen, withFix(fixes, { ...three, text: "" }), three), two);
  const all = [two, three].reduce((before, at) => withFix(before, { ...at, text: "a" }), fixes);
  assert.equal(nextHard(seen, all, three), null);
});

test("what is written last for a word counts", () => {
  assert.deepEqual(withFix(withFix([], { ...one, text: "a" }), { ...one, text: "b" }), [{ ...one, text: "b" }]);
});

test("languages have the name they have in the language of the window", () => {
  assert.equal(nameOfLanguage("en", "tr"), "İngilizce");
  assert.equal(nameOfLanguage("de", "fr"), "Allemand");
});
