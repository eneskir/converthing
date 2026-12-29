import assert from "node:assert/strict";
import { test } from "node:test";

import { object, words } from "./tr.ts";

test("a number has the ending that its last word asks for", () => {
  const said = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 106, 340, 900, 1000, 1005];
  assert.deepEqual(said.map((number) => `${number}${object(number)}`), [
    "0'ı", "1'i", "2'si", "3'ü", "4'ü", "5'i", "6'sı", "7'si", "8'i", "9'u", "10'u", "20'si", "30'u", "40'ı", "50'si", "60'ı", "70'i", "80'i", "90'ı", "100'ü", "106'sı", "340'ı", "900'ü", "1000'i", "1005'i",
  ]);
  assert.equal(words.ofFiles(5, 12), "12 dosyadan 5'i");
});
