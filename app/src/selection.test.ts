import assert from "node:assert/strict";
import { test } from "node:test";

import type { FileInfo, What } from "./bridge.ts";
import { act, asked, type Desk, EMPTY, groups, ready } from "./rows.ts";
import { type Choice, click, listKey, NONE, part, rowKey, selected, settle, type Step } from "./selection.ts";

const PNG: What = { ending: "png", family: "picture", isNamedRight: true, offers: ["jpg", "gif"], fits: ["jpg", "png"], usualWhenSmall: "png", suggested: "jpg", sizes: ["png", "jpg"], hasPages: true, canBeStraightened: true, isLocked: false };
const file = (path: string): FileInfo => ({ path, name: path, ending: "png", bytes: 5e6, what: PNG });
const five = act(EMPTY, { do: "add", files: ["a", "b", "c", "d", "e"].map(file) });

/** The desk and the choice after steps, one after the other. */
function go(...steps: ((desk: Desk, choice: Choice) => Step | null)[]) {
  let [desk, choice] = [five, NONE];
  for (const step of steps) {
    const next = step(desk, choice);
    if (next) [desk, choice] = [{ ...desk, open: next.open }, next.choice];
  }
  return { desk, choice, ids: selected(desk, choice) };
}
const plain = (id: number) => (desk: Desk, choice: Choice) => click(desk, choice, id, {});
const ctrl = (id: number) => (desk: Desk, choice: Choice) => click(desk, choice, id, { ctrlKey: true });
const shift = (id: number) => (desk: Desk, choice: Choice) => click(desk, choice, id, { shiftKey: true });
const key = (name: string, held = {}) => (desk: Desk, choice: Choice) => listKey(desk, choice, name, held);
const arrow = (at: number, name: string, held = {}) => (desk: Desk, choice: Choice) => rowKey(desk, choice, at, name, held)?.step ?? null;

test("a click chooses one, which is the open row", () => {
  const now = go(plain(2), plain(4));
  assert.deepEqual([now.ids, now.desk.open, now.choice.ids], [[4], 4, []]);
});

test("Ctrl and click adds and takes away; one that is left is open again", () => {
  const two = go(plain(4), ctrl(2));
  assert.deepEqual([two.ids, two.desk.open], [[2, 4], null]);
  const one = go(plain(4), ctrl(2), ctrl(4));
  assert.deepEqual([one.ids, one.desk.open], [[2], 2]);
  assert.deepEqual(go(plain(4), ctrl(4)).ids, []);
});

test("Shift and click takes the span from the last click, and Ctrl keeps what there is", () => {
  assert.deepEqual(go(plain(2), shift(4)).ids, [2, 3, 4]);
  assert.deepEqual(go(plain(4), shift(2)).ids, [2, 3, 4]);
  assert.deepEqual(go(plain(2), shift(5), shift(3)).ids, [2, 3]);
  assert.deepEqual(go(shift(3)).ids, [3]);
  const both = go(plain(1), ctrl(3), (desk, choice) => click(desk, choice, 5, { ctrlKey: true, shiftKey: true }));
  assert.deepEqual(both.ids, [1, 3, 4, 5]);
});

test("Ctrl and A chooses all, Escape none", () => {
  assert.deepEqual(go(key("a", { ctrlKey: true })).ids, [1, 2, 3, 4, 5]);
  assert.deepEqual(go(key("A", { metaKey: true })).ids, [1, 2, 3, 4, 5]);
  const none = go(plain(2), shift(3), key("Escape"));
  assert.deepEqual([none.ids, none.desk.open], [[], null]);
  assert.equal(listKey(five, NONE, "Escape", {}), null);
  assert.equal(listKey(five, NONE, "a", {}), null);
  assert.equal(listKey(five, NONE, "a", { ctrlKey: true, altKey: true }), null);
});

test("an arrow chooses the next row, with Shift it takes the span, with Ctrl it only goes there", () => {
  assert.deepEqual(go(plain(2), arrow(2, "ArrowDown")).ids, [3]);
  assert.deepEqual(go(plain(3), arrow(3, "ArrowDown", { shiftKey: true }), arrow(4, "ArrowDown", { shiftKey: true })).ids, [3, 4, 5]);
  assert.deepEqual(go(plain(3), arrow(3, "ArrowDown", { shiftKey: true }), arrow(4, "ArrowUp", { shiftKey: true })).ids, [3]);
  assert.deepEqual(go(arrow(2, "ArrowUp", { shiftKey: true })).ids, [1, 2]);
  assert.deepEqual(rowKey({ ...five, open: 2 }, NONE, 2, "ArrowDown", { ctrlKey: true }), { to: 3, step: null });
  assert.deepEqual(go(plain(2), arrow(4, " ", { ctrlKey: true })).ids, [2, 4]);
  assert.equal(rowKey(five, NONE, 5, "ArrowDown", {}), null);
  assert.equal(rowKey(five, NONE, 1, "ArrowUp", {}), null);
  assert.equal(rowKey(five, NONE, 1, " ", {}), null);
});

test("a span follows the list as it is sorted", () => {
  const before = go(plain(2), ctrl(4));
  const turned = { ...before.desk, rows: before.desk.rows.toReversed() };
  assert.deepEqual(selected(turned, before.choice), [4, 2]);
  const span = click(turned, { ids: [], anchor: 5 }, 3, { shiftKey: true });
  assert.deepEqual(span.choice.ids, [5, 4, 3]);
});

test("rows that leave the list leave the choice, and one that is left is open", () => {
  const before = go(plain(2), shift(4));
  const gone = (desk: Desk, ...ids: number[]) => ids.reduce((now, id) => act(now, { do: "remove", id }), desk);
  const two = gone(before.desk, 3);
  assert.deepEqual([selected(two, before.choice), settle(two, before.choice)!.choice.ids, settle(two, before.choice)!.open], [[2, 4], [2, 4], null]);
  const one = settle(gone(before.desk, 2, 3), before.choice)!;
  assert.deepEqual([one.choice.ids, one.open], [[], 4]);
  const none = settle(gone(before.desk, 2, 3, 4), before.choice)!;
  assert.deepEqual([none.choice.ids, none.open], [[], null]);
  assert.equal(settle(before.desk, before.choice), null);
  // The row where a span begins is gone: it begins at the first chosen one.
  assert.deepEqual(click(gone(before.desk, 2), before.choice, 5, { shiftKey: true }).choice.ids, [3, 4, 5]);
  // Opened from somewhere else, such as from the list of what to check.
  assert.deepEqual(settle({ ...before.desk, open: 5 }, before.choice), { choice: { ids: [], anchor: 2 }, open: 5 });
});

test("only the chosen are converted and get one format", () => {
  const now = go(plain(2), ctrl(4));
  const chosen = part(now.desk, now.ids);
  assert.deepEqual(ready(chosen).map((row) => row.id), [2, 4]);
  assert.deepEqual(groups(chosen)[0]!.fits("gif"), [2, 4]);
  const gif = act(now.desk, { do: "end", ids: groups(chosen)[0]!.fits("gif"), to: "gif" });
  assert.deepEqual(gif.rows.map((row) => row.to), ["jpg", "gif", "jpg", "gif", "jpg"]);
  const sent = asked(ready(part(gif, now.ids)), gif, { map: "Map", wave: "Wave" });
  assert.deepEqual([sent.wishes.map((wish) => wish.path), sent.taken], [["b", "d"], 15e6]);
});

test("choosing goes on while files are converted, and those that work stay", () => {
  const now = go(plain(1), ctrl(2));
  const working = act(now.desk, { do: "begin", ids: [1, 2] });
  const more = click(working, now.choice, 3, { ctrlKey: true });
  assert.deepEqual([more.choice.ids, ready(part(working, more.choice.ids)).map((row) => row.id)], [[1, 2, 3], [3]]);
  const kept = act(working, { do: "remove", id: 1 });
  assert.deepEqual(selected(kept, now.choice), [1, 2]);
});
