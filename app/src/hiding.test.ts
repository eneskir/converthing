import assert from "node:assert/strict";
import { test } from "node:test";

import { actHiding, covered, EMPTY_HIDING, type Hiding, type HidingAct, isOn, type Mark, places, tellsName } from "./hiding.ts";

const place = (page: number, top: number) => ({ page, left: 0.1, top, width: 0.2, height: 0.02 });
const mark = (what: Mark["what"], text: string, top: number): Mark => ({ what, text, places: [place(0, top)] });
const [NAME, AGAIN, DATE] = [mark("name", "Name Surname", 0.1), mark("name", "Surname", 0.2), mark("date", "9 March", 0.3)];
const after = (...actions: HidingAct[]): Hiding => actions.reduce(actHiding, actHiding(EMPTY_HIDING, { do: "found", pages: 3, marks: [NAME, AGAIN, DATE] }));

test("all that was found is covered but the dates", () => {
  assert.deepEqual(covered(after()), [NAME, AGAIN]);
  assert.deepEqual(covered(after({ do: "kind", kind: "date", isOn: true })), [NAME, AGAIN, DATE]);
});

test("one mark is turned on or off by itself, and its kind settles all of them again", () => {
  const without = after({ do: "turn", mark: AGAIN });
  assert.deepEqual(covered(without), [NAME]);
  assert.ok(isOn(actHiding(without, { do: "turn", mark: AGAIN }), AGAIN));
  assert.deepEqual(covered(actHiding(without, { do: "kind", kind: "name", isOn: true })), [NAME, AGAIN]);
  assert.deepEqual(covered(after({ do: "turn", mark: DATE }, { do: "kind", kind: "name", isOn: false })), [DATE]);
});

test("words are covered while they are typed, and stay once they are added", () => {
  const own = mark("own", "window", 0.5);
  const typed = after({ do: "type", text: "window " }, { do: "placed", text: "window ", marks: [own] });
  assert.equal(covered(typed).length, 3);
  const added = actHiding(typed, { do: "add" });
  assert.deepEqual([added.typed.text, added.words], ["", [{ text: "window", marks: [own], isPlaced: true }]]);
  assert.equal(covered(actHiding(added, { do: "drop", text: "window" })).length, 2);
  assert.equal(covered(actHiding(typed, { do: "type", text: "" })).length, 2);
});

test("an answer that comes after the word was added still counts, and one for other words does not", () => {
  const own = mark("own", "window", 0.5);
  const added = after({ do: "type", text: "window" }, { do: "add" });
  assert.equal(added.words[0]!.isPlaced, false);
  assert.equal(covered(actHiding(added, { do: "placed", text: "window", marks: [own] })).length, 3);
  assert.equal(covered(actHiding(added, { do: "placed", text: "wind", marks: [own] })).length, 2);
});

test("areas are covered until they are taken off", () => {
  const area = place(2, 0.7);
  const drawn = after({ do: "area", place: area });
  assert.ok(places(drawn).includes(area));
  assert.equal(places(actHiding(drawn, { do: "clear", place: area })).length, 2);
});

test("after a change the file that was made is not the result any more", () => {
  const news = { is: "done", place: 0, output: "a.pdf", also: null, bytes: 1, layers: 0, losses: [] } as const;
  const done = after({ do: "begin" }, { do: "news", news: { ...news, losses: [] } });
  assert.deepEqual([done.state.is, done.isResult], ["done", true]);
  assert.equal(actHiding(done, { do: "turn", mark: NAME }).state.is, "waiting");
  assert.equal(actHiding(done, { do: "news", news: { is: "working", place: 0, done: 0.4 } }).state.is, "done");
});

test("a name that is covered is not told by the name of the file", () => {
  assert.ok(tellsName(after(), "name_surname cv"));
  assert.ok(!tellsName(after(), "letter"));
  assert.ok(!tellsName(after({ do: "kind", kind: "name", isOn: false }), "Surname"));
  const turkish = actHiding(EMPTY_HIDING, { do: "found", pages: 1, marks: [mark("name", "İLK IŞIK", 0.1)] });
  assert.ok(tellsName(turkish, "ışık-sözleşme"));
});

test("no page is left out of reach", () => {
  assert.equal(after({ do: "page", page: 7 }).page, 2);
  assert.equal(after({ do: "page", page: -1 }).page, 0);
});
