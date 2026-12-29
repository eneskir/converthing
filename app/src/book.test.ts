import assert from "node:assert/strict";
import { test } from "node:test";

import { actBook, type Book, type BookAct, byFile, EMPTY_BOOK, slot } from "./book.ts";
import type { News, Why } from "./bridge.ts";

const LOCKED: Why = { word: "locked", bytes: null, detail: "" };
const after = (book: Book, ...actions: BookAct[]): Book => actions.reduce(actBook, book);
/** Files 1 of three pages, 2 of one page, 3 of none that can go in. */
const FULL = after(EMPTY_BOOK, { do: "come", files: [{ row: 1, count: 3, why: null }, { row: 2, count: 1, why: null }, { row: 3, count: 0, why: LOCKED }] });
const ids = (book: Book) => book.leaves.map(({ id }) => id);
const choose = (id: number, way: "alone" | "more" | "upTo" = "alone"): BookAct => ({ do: "choose", id, way });
const DONE: News = { is: "done", place: 0, output: "a.pdf", also: null, bytes: 9, layers: 0, losses: [] };

test("the pages of all files come in once, in their order", () => {
  assert.deepEqual(FULL.leaves.map(({ row, number }) => [row, number]), [[1, 0], [1, 1], [1, 2], [2, 0]]);
  assert.deepEqual(FULL.refused, [{ row: 3, why: LOCKED }]);
  assert.equal(after(FULL, { do: "come", files: [{ row: 1, count: 3, why: null }] }), FULL);
});

test("chosen pages move together and keep their order", () => {
  const two = after(FULL, choose(3), choose(1, "more"));
  assert.deepEqual(ids(after(two, { do: "move", before: null })), [2, 4, 1, 3]);
  assert.deepEqual(ids(after(two, { do: "move", before: 2 })), [1, 3, 2, 4]);
  assert.deepEqual(ids(after(two, { do: "move", before: 3 })), [2, 1, 3, 4]);
  assert.deepEqual(ids(after(FULL, choose(2), { do: "step", by: 1 })), [1, 3, 2, 4]);
  assert.deepEqual(ids(after(FULL, choose(1), choose(2, "upTo"), { do: "step", by: 1 })), [3, 1, 2, 4]);
  const still = after(FULL, choose(4));
  assert.equal(after(still, { do: "step", by: 1 }), still);
  assert.equal(after(still, { do: "move", before: null }), still);
});

test("a row of pages is chosen from where it began", () => {
  const row = after(FULL, choose(3), choose(1, "upTo"));
  assert.deepEqual(row.chosen, [1, 2, 3]);
  assert.deepEqual(after(row, choose(4, "upTo")).chosen, [3, 4]);
});

test("pages turn, go, and come back", () => {
  const turned = after(FULL, choose(1), { do: "turn", by: -1 });
  assert.equal(turned.leaves[0]!.turns, 3);
  assert.equal(after(turned, { do: "turn", by: 1 }).leaves[0]!.turns, 0);
  const less = after(turned, choose(2), { do: "remove" });
  assert.deepEqual([ids(less), less.at, less.chosen], [[1, 3, 4], 3, []]);
  const back = after(less, { do: "undo" });
  assert.deepEqual([ids(back), back.leaves[0]!.turns], [[1, 2, 3, 4], 3]);
  assert.equal(after(back, { do: "undo" }).leaves[0]!.turns, 0);
  assert.equal(after(FULL, { do: "undo" }), FULL);
});

test("other files are another PDF, with nothing of the last one", () => {
  const wished = after(FULL, { do: "name", name: "all" }, { do: "limit", under: 9 }, { do: "straighten", is: true }, { do: "searchable", is: true });
  assert.equal(after(wished, { do: "keep", rows: [2] }).name, "all");
  assert.deepEqual(after(wished, { do: "keep", rows: [7] }), { ...EMPTY_BOOK, nextId: 5 });
});

test("a page can be left as it is while the others are straightened", () => {
  const book = after(FULL, { do: "straighten", is: true }, choose(1), { do: "leave", asItIs: true });
  assert.deepEqual(book.leaves.map(({ asItIs }) => asItIs), [true, false, false, false]);
  assert.equal(after(book, { do: "leave", asItIs: true }), book);
  assert.equal(after(book, { do: "undo" }).leaves[0]!.asItIs, false);
  const made = after(book, { do: "begin" }, { do: "news", news: DONE });
  assert.equal(after(made, { do: "searchable", is: true }).state.is, "waiting");
});

test("the pages can become a comic instead", () => {
  const comic = after(FULL, { do: "become", ending: "cbz" });
  assert.equal(comic.ending, "cbz");
  const made = after(comic, { do: "begin" }, { do: "news", news: DONE });
  assert.equal(after(made, { do: "become", ending: "pdf" }).state.is, "waiting");
});

test("what came or went with its file is not changed by going back", () => {
  const more = after(FULL, choose(1), { do: "remove" }, { do: "come", files: [{ row: 5, count: 1, why: null }] }, { do: "undo" });
  assert.deepEqual(ids(more), [1, 2, 3, 4, 5]);
  const less = after(FULL, choose(1), { do: "turn", by: 1 }, { do: "keep", rows: [2] }, { do: "undo" });
  assert.deepEqual([ids(less), less.refused, less.known], [[4], [], [2]]);
});

test("nothing changes while the file is made, and a change afterwards asks for a new one", () => {
  const busy = after(FULL, choose(1), { do: "begin" });
  assert.equal(after(busy, { do: "remove" }), busy);
  assert.equal(after(busy, { do: "name", name: "b" }), busy);
  const done = after(busy, { do: "news", news: DONE });
  assert.equal(done.state.is, "done");
  assert.equal(after(done, choose(2)).state.is, "done");
  assert.equal(after(done, { do: "turn", by: 1 }).state.is, "waiting");
  assert.equal(after(done, { do: "news", news: { is: "working", place: 0, done: 0.5 } }), done);
});

test("a failure names the file at fault, or none", () => {
  const failed = (place: number) => after(FULL, { do: "begin" }, { do: "news", news: { is: "failed", place, why: LOCKED } });
  assert.deepEqual([failed(3).guilty, failed(4).guilty], [2, null]);
});

test("the pointer is always between two pages, or at an end", () => {
  const grid = { columns: 3, across: 100, down: 200, count: 5 };
  const at = (x: number, y: number) => slot(x, y, grid).place;
  assert.deepEqual([at(-50, -50), at(40, 10), at(60, 10), at(290, 10), at(900, 10)], [0, 0, 1, 3, 3]);
  assert.deepEqual([at(0, 210), at(900, 210), at(900, 5000)], [3, 5, 5]);
  assert.deepEqual(slot(0, 0, { ...grid, count: 0 }), { place: 0, row: 0, column: 0 });
});

test("losses stand under their files, those of the whole come first", () => {
  const losses = [{ layer: "b.pdf", what: "x" }, { layer: "", what: "y" }, { layer: "b.pdf", what: "z" }];
  assert.deepEqual(byFile(losses), [["", ["y"]], ["b.pdf", ["x", "z"]]]);
});
