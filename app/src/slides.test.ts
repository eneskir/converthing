import assert from "node:assert/strict";
import { test } from "node:test";

import type { FileInfo, What } from "./bridge.ts";
import { read, told } from "./lasting.ts";
import { act, asked, canBeShown, EMPTY, isStanding } from "./rows.ts";
import { actShow, EMPTY_SHOW, ofChosen, type Show, type ShowAct, times, usual, whole } from "./slides.ts";

const after = (show: Show, ...actions: ShowAct[]): Show => actions.reduce(actShow, show);
const come = (...rows: number[]): ShowAct => ({ do: "come", files: rows.map((row) => ({ row, count: 1, why: null })) });
const choose = (id: number, way: "alone" | "more" = "alone"): ShowAct => ({ do: "choose", id, way });
const last = (seconds: number | null): ShowAct => ({ do: "last", seconds });
const sound = (seconds: number | null): ShowAct => ({ do: "sound", sound: { path: "a.wav", seconds } });
const THREE = after(EMPTY_SHOW, come(1, 2, 3));
/** The second one is seen for a second and a half. */
const TIMED = after(THREE, choose(2), last(1.5));

test("each picture is seen for its time, as the converter counts it", () => {
  assert.deepEqual(times(TIMED), [3, 1.5, 3]);
  assert.deepEqual(times(after(TIMED, { do: "each", seconds: 2 })), [2, 1.5, 2]);
  assert.deepEqual(times(after(TIMED, sound(11.5))), [5, 1.5, 5]);
  assert.deepEqual(times(after(TIMED, { do: "each", seconds: 2 }, sound(10))), [2, 1.5, 6.5]);
  assert.deepEqual(times(after(TIMED, { do: "each", seconds: 2 }, sound(1))), [2, 1.5, 2]);
  assert.deepEqual(times(after(TIMED, sound(null))), [3, 1.5, 3]);
  assert.deepEqual([times(after(EMPTY_SHOW, sound(9))), whole(EMPTY_SHOW), usual(EMPTY_SHOW)], [[], 0, 3]);
  assert.equal(whole(TIMED), 7.5);
});

test("a sound that is taken off again leaves the times as they were", () => {
  const with_ = after(TIMED, sound(60));
  assert.equal(usual(with_), 29.25);
  assert.deepEqual(times(after(with_, { do: "sound", sound: null })), times(TIMED));
});

test("the chosen pictures get one time, which can be taken back", () => {
  const two = after(THREE, choose(1), choose(3, "more"), last(8));
  assert.deepEqual([times(two), ofChosen(two)], [[8, 3, 8], 8]);
  assert.equal(ofChosen(after(two, choose(2, "more"))), undefined);
  assert.equal(ofChosen(after(two, choose(2))), null);
  assert.equal(after(two, last(8)), two);
  assert.deepEqual(times(after(two, { do: "undo" })), [3, 3, 3]);
  assert.deepEqual(times(after(two, last(null))), [3, 3, 3]);
});

test("a time stays with its picture when that moves, and goes with it", () => {
  assert.deepEqual(times(after(TIMED, { do: "move", before: null })), [3, 3, 1.5]);
  assert.deepEqual(times(after(TIMED, { do: "remove" })), [3, 3]);
  assert.deepEqual(times(after(TIMED, { do: "keep", rows: [2] })), [1.5]);
  assert.deepEqual(after(TIMED, { do: "each", seconds: 4 }, { do: "keep", rows: [] }), { ...EMPTY_SHOW, nextId: 4 });
});

test("nothing changes while the video is made, and a wish afterwards asks for a new one", () => {
  const busy = after(TIMED, { do: "begin" });
  for (const action of [last(2), sound(3), { do: "each", seconds: 1 }, come(4)] as ShowAct[]) assert.equal(after(busy, action), busy);
  const failed = after(busy, { do: "news", news: { is: "failed", place: 1, why: { word: "damaged", bytes: null, detail: "" } } });
  assert.equal(failed.guilty, 2);
  assert.equal(after(failed, sound(3)).state.is, "waiting");
});

test("a time is read as people write it", () => {
  const texts = ["8", " 8 sn ", "1,5 s", "0.25", "5 Sek.", "5 秒", "2 min", "2 dk", "2 分", "1:05", "0:07.5"];
  assert.deepEqual(texts.map(read), [8, 8, 1.5, 0.25, 5, 5, 120, 120, 120, 65, 7.5]);
  assert.deepEqual(["", "0", "-3", "8 ms", "1:75", "1:05 min", "abc", "3 s 4", "90000"].map(read), Array(9).fill(null));
});

test("a time that is told can be read again", () => {
  assert.deepEqual([told(3, 2, "tr", "sn"), told(1.25, 2, "tr", "sn"), told(21.333, 1, "en", "s"), told(1200, 1, "de", "Sek.")], ["3 sn", "1,25 sn", "21.3 s", "1200 Sek."]);
  assert.equal(read(told(1.25, 2, "de", "Sek.")), 1.25);
});

const what = (family: What["family"], ending: string, others: Partial<What> = {}): What => ({
  ending, family, isNamedRight: true, offers: ["mp3", "mp4", "png"], fits: [], usualWhenSmall: null, suggested: null, sizes: [], hasPages: false, canBeStraightened: false, isLocked: false, ...others,
});
const file = (path: string, of: What): FileInfo => ({ path, name: path, ending: of.ending, bytes: 1, what: of });

test("pictures can be shown, and pages of documents cannot", () => {
  const { rows } = act(EMPTY, { do: "add", files: [file("a", what("picture", "jpg", { hasPages: true })), file("b", what("document", "pdf", { hasPages: true })), file("c", what("sound", "wav"))] });
  assert.deepEqual(rows.map(canBeShown), [true, false, false]);
});

test("a picture goes with a sound only while that becomes a video", () => {
  const added = act(act(EMPTY, { do: "add", files: [file("a", what("sound", "wav"))] }), { do: "still", id: 1, still: "cover.jpg" });
  const still = (to: string) => {
    const desk = act(added, { do: "end", ids: [1], to });
    return [isStanding(desk.rows[0]!, desk), asked(desk.rows, desk, { map: "", wave: "" }).wishes[0]!.still];
  };
  assert.deepEqual(["mp4", "mp3", "png"].map(still), [[true, "cover.jpg"], [false, null], [false, null]]);
});
