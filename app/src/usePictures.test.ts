import assert from "node:assert/strict";
import { test } from "node:test";

import { actBook, type BookAct, EMPTY_BOOK } from "./book.ts";
import { paperIn, type Pictures, shownOf } from "./usePictures.ts";

const picture = (address: string) => ({ address, ratio: 1 });
/** Of three files with one page each: a photo of paper, a photo without, a document. */
const SEEN: Pictures = new Map([["1 0", picture("lies")], ["1 0 straight", picture("straight")], ["2 0", picture("lake")], ["2 0 straight", null], ["3 0", picture("page")]]);
const book = (...actions: BookAct[]) => actions.reduce(actBook, actBook(EMPTY_BOOK, { do: "come", files: [1, 2, 3].map((row) => ({ row, count: 1, why: null })) }));
const ON: BookAct = { do: "straighten", is: true };
const ALL: BookAct = { do: "chooseAll", is: true };
const LEAVE: BookAct = { do: "leave", asItIs: true };
const choose = (id: number): BookAct => ({ do: "choose", id, way: "alone" });

test("a page is shown as it will be", () => {
  const shown = (...actions: BookAct[]) => { const made = book(...actions); return made.leaves.map((leaf) => shownOf(leaf, made, SEEN)?.address); };
  assert.deepEqual(shown(), ["lies", "lake", "page"]);
  assert.deepEqual(shown(ON), ["straight", "lake", "page"]);
  assert.deepEqual(shown(ON, choose(1), LEAVE), ["lies", "lake", "page"]);
});

test("only paper that was found can be left as it is, or straightened again", () => {
  const paper = (...actions: BookAct[]) => paperIn(book(...actions), SEEN);
  assert.equal(paper(ALL), null);
  assert.equal(paper(ON, ALL), "straight");
  assert.equal(paper(ON, choose(2)), null);
  assert.equal(paper(ON, ALL, LEAVE), "asItIs");
  assert.equal(paper(ON, ALL, LEAVE, choose(3)), null);
});
