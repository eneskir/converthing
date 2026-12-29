import assert from "node:assert/strict";
import { test } from "node:test";

import type { FileInfo, What } from "./bridge.ts";
import { act, asked, type Desk, EMPTY, endings, ready, result } from "./rows.ts";
import { canTake, offered } from "./titles.ts";

const MOV: What = {
  ending: "mov", family: "video", isNamedRight: true, offers: ["mp4", "gif", "avi", "mkv"], fits: ["mp4", "mov"], usualWhenSmall: "mp4", suggested: null, sizes: [], hasPages: false, canBeStraightened: false, isLocked: false,
};
const SRT: What = { ...MOV, ending: "srt", family: "document", offers: ["vtt"], fits: [], usualWhenSmall: null };
const LINK: What = { ...SRT, ending: "url", offers: ["svg", "png", "pdf"], suggested: "svg" };
const file = (path: string, what: What): FileInfo => ({ path, name: path, ending: what.ending, bytes: 5e6, what });
const desk = (...files: FileInfo[]): Desk => act(EMPTY, { do: "add", files });
const sent = (now: Desk) => asked(ready(now), now, { map: "", wave: "" }).wishes;
const chosen = (now: Desk) => act(now, { do: "subtitle", id: 1, file: "a.srt" });

test("subtitles make a video ready, and go only where tracks can be", () => {
  const video = desk(file("a.mov", MOV));
  assert.deepEqual(sent(video), []);
  const with_ = chosen(video);
  assert.equal(result(with_.rows[0]!, with_), "mov");
  assert.deepEqual(sent(with_)[0]!.subtitles, ["a.srt"]);
  for (const to of ["gif", "avi"]) {
    const other = act(with_, { do: "end", ids: [1], to });
    assert.equal(canTake(other.rows[0]!, other), false);
    assert.equal(sent(other)[0]!.subtitles, undefined);
  }
  const limited = act(with_, { do: "limit", id: 1, under: 1e6 });
  assert.deepEqual(sent(limited)[0]!.subtitles, ["a.srt"]);
  assert.deepEqual(sent(act(with_, { do: "subtitle", id: 1, file: null })), []);
});

test("the file with the name of the video is offered first and none is chosen by itself", () => {
  const now = desk(file("C:/v/trip.mov", MOV), file("C:/w/other.srt", SRT));
  const found = offered("C:/v/trip.mov", ["C:/v/b.srt", "C:/v/Trip.en.srt", "C:/v/trip.srt"], now.rows, null);
  assert.deepEqual(found.map((one) => one.told), ["trip.srt", "Trip.en.srt", "b.srt", "other.srt"]);
  assert.equal(now.rows[0]!.subtitle, undefined);
  assert.deepEqual(offered("C:/v/trip.mov", ["C:/v/a.srt"], [], "D:/a.srt").map((one) => one.told), ["C:/v/a.srt", "D:/a.srt"]);
});

test("a link becomes a code and is not offered as itself", () => {
  const now = desk(file("g.url", LINK));
  assert.deepEqual(endings(now.rows[0]!, now), ["svg", "png", "pdf"]);
  assert.equal(sent(now)[0]!.to, "svg");
});
