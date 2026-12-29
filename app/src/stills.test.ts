import assert from "node:assert/strict";
import { test } from "node:test";

import { asked, BEST_ONE, clock, every, fitted, hands, inSight, keeper, last, moved, plainClock, pulled, readCount, readEvery, readMoment } from "./stills.ts";

const HOURS = 7200;

test("times are told as players show them", () => {
  assert.deepEqual([0, 42, 42.4, 108, 3723.5].map((second) => clock(second, "en")), ["0:00", "0:42", "0:42.4", "1:48", "1:02:03.5"]);
  assert.equal(clock(42.4, "tr"), "0:42,4");
  assert.equal(clock(0.3 * 3, "en"), "0:00.9");
  assert.equal(plainClock(108.96, "en"), "1:48");
});

test("what is told can be written, and what it means is the same", () => {
  for (const second of [0, 7, 42.4, 60, 108, 3599.9, 3723.5]) {
    for (const language of ["en", "tr"]) assert.equal(readMoment(clock(second, language), HOURS), second);
  }
  assert.deepEqual(["42", " 42 s", "42 sn", "42 Sek.", "42秒", "0:42", "1:02:03.5"].map((text) => readMoment(text, HOURS)), [42, 42, 42, 42, 42, 42, 3723.5]);
  assert.deepEqual(["", "x", "-3", "1:", "1:75", "1:2:3:4", "1e5", "0:42:"].map((text) => readMoment(text, HOURS)), Array(8).fill(null));
});

test("a moment lies in the video", () => {
  assert.equal(readMoment("1:48", 108.04), 108);
  assert.equal(readMoment("1:48", 107.98), 107.9);
  assert.equal(readMoment("1:49", 108.04), null);
  assert.equal(last(108.04), 108);
});

test("the keys lead through the video and stop at its ends", () => {
  assert.deepEqual(["ArrowRight", "ArrowLeft", "PageUp", "Home", "End", "a"].map((key) => moved(42.4, 108.04, key, false)), [43.4, 41.4, 52.4, 0, 108, null]);
  assert.deepEqual([moved(42, 108, "ArrowRight", true), moved(3, 108, "ArrowLeft", true), moved(107.5, 108, "ArrowRight", false)], [52, 0, 108]);
  assert.equal(moved(1.2, 6, "ArrowRight", false), 1.3);
});

test("the handle takes tenths only where a hand can hit them", () => {
  assert.deepEqual([pulled(0.39, 108, 696), pulled(0.39, HOURS, 696), pulled(-1, 108, 696), pulled(2, 108.04, 696)], [42.1, 2808, 0, 108]);
});

test("several pictures come as many as are seen at a glance", () => {
  assert.deepEqual([6, 45, 108, 600, HOURS, 1e6].map((seconds) => every(BEST_ONE, seconds)), [1, 2, 5, 30, 300, 3600]);
  assert.equal(every({ ...BEST_ONE, every: 12 }, 108), 12);
  assert.deepEqual(["5", "5 sn", "0,5", "1:30", "0", "x"].map(readEvery), [5, 5, 0.5, 90, null, null]);
});

test("the converter is asked only for what belongs to the chosen way", () => {
  const all = { at: 42, every: 5, count: 12, size: [1200, null] as [number, null] };
  assert.deepEqual(asked({ ...all, way: "one" }, 108), { way: "one", at: 42 });
  assert.deepEqual(asked({ ...all, way: "several", every: null }, 108), { way: "several", every: 5 });
  assert.deepEqual(asked({ ...all, way: "sheet" }, 108), { way: "sheet", count: 12, size: [1200, null] });
});

test("a sheet stays whole in the size somebody wrote", () => {
  assert.deepEqual(fitted([2000, 1000], [1200, null]), [1200, 600]);
  assert.deepEqual(fitted([2000, 1000], [1200, 400]), [800, 400]);
  assert.deepEqual(fitted([2000, 1000], [4000, 9000]), [4000, 2000]);
  assert.deepEqual(["20", " 7 ", "0", "101", "2.5", ""].map(readCount), [20, 7, null, null, null, null]);
});

test("only the rows in sight are drawn", () => {
  assert.deepEqual(inSight({ top: 0, height: 600, pitch: 135, columns: 4, count: 22 }), [0, 6]);
  assert.deepEqual(inSight({ top: 135_000, height: 600, pitch: 135, columns: 4, count: 72_000 }), [999, 1006]);
  assert.deepEqual(inSight({ top: 900, height: 600, pitch: 135, columns: 4, count: 3 }), [1, 1]);
});

test("what was asked for last is done first, and what nobody waits for not at all", async () => {
  const take = hands(1);
  const [stays, goes] = [new AbortController(), new AbortController()];
  const done: string[] = [];
  const work = (name: string) => async () => { done.push(name); await Promise.resolve(); };
  const first = [take(work("a"), stays.signal), take(work("b"), stays.signal)];
  const gone = assert.rejects(take(work("gone"), goes.signal));
  goes.abort();
  await Promise.resolve();
  const later = take(work("c"), stays.signal);
  await Promise.all([...first, later, gone]);
  assert.deepEqual(done, ["a", "c", "b"]);
});

test("an answer is kept, a failure is not, and the oldest goes", async () => {
  const gone: unknown[] = [];
  const keep = keeper(2, (value) => gone.push(value));
  let count = 0;
  const make = async () => (count += 1);
  assert.deepEqual([await keep("a", make), await keep("a", make), await keep("b", make)], [1, 1, 2]);
  await assert.rejects(keep("a bad one", async () => { throw new Error("no"); }));
  await keep("b", make);
  await keep("c", make);
  await keep("d", make);
  assert.equal(await keep("b", make), 5);
  assert.deepEqual(gone, [1, 2, 3]);
});
