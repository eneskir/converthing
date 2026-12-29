import assert from "node:assert/strict";
import { test } from "node:test";

import type { FileInfo, News, What } from "./bridge.ts";
import { type Act, act, alike, asked as askedWith, type Desk, EMPTY, endings, groups, isDrawn, isRepaired, large, ready, result, results, type Row, willChange, wrongEnding } from "./rows.ts";
import { folderOf } from "./path.ts";
import { exact, length, read, told } from "./size.ts";
import { BEST_ONE } from "./stills.ts";

const HEIC: What = {
  ending: "heic", family: "picture", isNamedRight: true, offers: ["jpg", "png", "gif"], fits: ["jpg", "png"], usualWhenSmall: "jpg", suggested: "jpg", sizes: ["heic", "jpg", "png", "gif"], hasPages: true, canBeStraightened: true, isLocked: false,
};
const file = (path: string, what: What | null): FileInfo => ({ path, name: path, ending: what?.ending ?? "", bytes: 5e6, what });
const PNG: What = { ...HEIC, ending: "png", offers: ["jpg", "gif"], fits: ["jpg", "png"], usualWhenSmall: "png", suggested: null };
const DOC: What = { ...HEIC, ending: "docx", family: "document", offers: [], fits: [], usualWhenSmall: null, suggested: null };

const WAV: What = { ...DOC, ending: "wav", family: "sound", offers: ["mp3", "m4a", "png"], fits: ["mp3"], usualWhenSmall: "mp3" };

const asked = (rows: Row[], now: Desk) => askedWith(rows, now, { map: "Map", wave: "Wave" });
const desk = (...files: FileInfo[]): Desk => act(EMPTY, { do: "add", files });

test("a file is added once, with the ending it most likely needs", () => {
  const two = act(desk(file("a", HEIC)), { do: "add", files: [file("a", HEIC), file("b", PNG), file("b", PNG)] });
  assert.deepEqual(two.rows.map((row) => [row.id, row.file.path, row.to]), [[1, "a", "jpg"], [2, "b", null]]);
  assert.deepEqual(ready(two).map((row) => row.id), [1]);
});

test("a short text becomes a code, and a document is read out by the voice somebody chose", () => {
  const note = desk(file("note", { ...DOC, ending: "txt", offers: ["pdf", "docx", "mp3"], codes: ["qr", "bars"] }));
  const code = act(note, { do: "code", id: 1, code: "bars" });
  assert.deepEqual([result(code.rows[0]!, code), endings(code.rows[0]!, code)], ["svg", ["svg", "png", "pdf"]]);
  const pdf = act(code, { do: "end", ids: [1], to: "pdf" });
  assert.deepEqual(asked(pdf.rows, pdf).wishes.map((wish) => [wish.to, wish.code]), [["pdf", "bars"]]);
  const plain = act(pdf, { do: "code", id: 1, code: null });
  assert.deepEqual([result(plain.rows[0]!, plain), plain.rows[0]!.code], [null, null]);
  const loud = act(act(plain, { do: "voice", id: 1, voice: "Zira" }), { do: "end", ids: [1], to: "mp3" });
  assert.equal(asked(loud.rows, loud).wishes[0]!.voice, "Zira");
  const quiet = act(loud, { do: "end", ids: [1], to: "pdf" });
  assert.equal(asked(quiet.rows, quiet).wishes[0]!.voice, undefined);
});

test("speech is written down accurately, and only where a video has no subtitles of its own", () => {
  const talk = act(desk(file("talk", { ...WAV, offers: ["mp3", "txt"], hears: ["txt"] })), { do: "end", ids: [1], to: "txt" });
  const measured = (now: Desk, hasSubtitles: boolean): Desk => ({ ...now, rows: now.rows.map((row) => ({ ...row, measures: { size: null, seconds: 60, hasSubtitles } })) });
  const wish = (now: Desk) => asked(now.rows, now).wishes[0]!;
  assert.equal(wish(measured(talk, false)).care, "accurate");
  assert.equal(wish(measured(talk, true)).care, undefined);
  assert.equal(wish(act(measured(talk, true), { do: "care", id: 1, care: "fast" })).care, "fast");
  assert.equal(wish(act(act(measured(talk, false), { do: "care", id: 1, care: "fast" }), { do: "end", ids: [1], to: "mp3" })).care, undefined);
});

test("without its background a picture becomes one that can be seen through, until it is wanted again", () => {
  const touches = ["heic", "jpg", "png"];
  const now = desk(file("a", { ...HEIC, touches }));
  const touch = (from: Desk, noGround: boolean, times: 1 | 2 | 4) => act(from, { do: "touch", id: 1, touch: { noGround, times } });
  const cut = touch(now, true, 1);
  assert.deepEqual([result(cut.rows[0]!, cut), asked(cut.rows, cut).wishes[0]!.touch], ["png", { noGround: true, times: 1 }]);
  assert.equal(result(touch(cut, false, 1).rows[0]!, touch(cut, false, 1)), "jpg");
  // Whoever chooses a kind afterwards means it.
  const chosen = act(cut, { do: "end", ids: [1], to: "jpg" });
  assert.equal(asked(chosen.rows, chosen).wishes[0]!.touch?.noGround, true);
  const moving = act(cut, { do: "end", ids: [1], to: "gif" });
  assert.equal(asked(moving.rows, moving).wishes[0]!.touch, undefined);
});

test("a picture that is only made larger keeps its kind, and has something to convert", () => {
  const now = desk(file("a", { ...PNG, touches: ["png", "jpg"] }));
  const large = act(now, { do: "touch", id: 1, touch: { noGround: false, times: 4 } });
  assert.deepEqual([result(large.rows[0]!, large), ready(large).length], ["png", 1]);
  assert.deepEqual(asked(large.rows, large).wishes[0]!.touch, { noGround: false, times: 4 });
  assert.equal(ready(now).length, 0);
});

test("a wrong ending is told until the file has a right one", () => {
  const wrong = (what: What): FileInfo => ({ ...file("a", what), ending: "kpg" });
  const now = desk(wrong({ ...PNG, isNamedRight: false, suggested: "jpg" }));
  assert.deepEqual([wrongEnding(now.rows[0]!), willChange(now.rows[0]!, now)], ["kpg", true]);
  const left = act(now, { do: "end", ids: [1], to: "png" });
  assert.deepEqual([wrongEnding(left.rows[0]!), willChange(left.rows[0]!, left)], ["kpg", false]);
  const smaller = act(left, { do: "limit", id: 1, under: 1e6 });
  assert.deepEqual([result(smaller.rows[0]!, smaller), willChange(smaller.rows[0]!, smaller)], ["png", true]);
  const begun = act(act(now, { do: "begin", ids: [1] }), { do: "over", ends: [{ is: "done", place: 0, output: "a.jpg", also: null, bytes: 1, layers: 0, losses: [] }] });
  assert.equal(wrongEnding(begun.rows[0]!), null);
  assert.equal(wrongEnding(desk(file("b", PNG)).rows[0]!), null);
});

test("a file that is named wrong gets the right ending in a copy", () => {
  const mended = (what: What, ending: string): FileInfo => ({ ...file("a", { ...what, isNamedRight: false, offers: [what.ending, ...what.offers], suggested: what.ending }), ending });
  for (const ending of ["dat", ""]) {
    const now = desk(mended(DOC, ending));
    const [row] = now.rows;
    assert.deepEqual([result(row!, now), willChange(row!, now), ready(now).length, endings(row!, now)], ["docx", true, 1, ["docx"]]);
    assert.deepEqual(groups(now), []);
  }
  const both = desk(mended(PNG, "dat"), { ...file("b", PNG), path: "b" });
  assert.deepEqual([both.rows.map((row) => row.to), groups(both)[0]!.endings], [["png", null], ["png", "jpg", "gif"]]);
  const kept = act(both, { do: "end", ids: [1, 2], to: null });
  assert.deepEqual([ready(kept), groups(kept)[0]!.chosen], [[], null]);
  const again = act(kept, { do: "end", ids: [1, 2], to: "png" });
  assert.deepEqual(again.rows.map((row) => row.to), ["png", null]);
});

test("the ending it has means: leave it", () => {
  const same = act(desk(file("a", HEIC)), { do: "end", ids: [1], to: "heic" });
  assert.equal(result(same.rows[0]!, same), null);
  assert.deepEqual(ready(same), []);
});

test("an ending can be chosen for all files of the same kind that are still to be converted", () => {
  let now = desk(file("a", PNG), file("b", HEIC), file("c", PNG), file("d", PNG), file("e", PNG));
  now = act(act(now, { do: "begin", ids: [5] }), { do: "news", news: { is: "done", place: 0, output: "e.gif", also: null, bytes: 1, layers: 0, losses: [] } });
  now = act(now, { do: "over", ends: [] });
  assert.deepEqual(alike(now.rows[0]!, now), [3, 4]);
  now = act(now, { do: "end", ids: [1, ...alike(now.rows[0]!, now)], to: "gif" });
  assert.deepEqual(now.rows.map((row) => row.to), ["gif", "jpg", "gif", "gif", null]);
  assert.equal(now.rows[4]!.state.is, "done");
});

test("files of one family are chosen for together, and what one cannot become it leaves", () => {
  const now = desk(file("a", HEIC), file("b", PNG), file("c", DOC));
  const [pictures, ...others] = groups(now);
  assert.deepEqual(others, []);
  assert.deepEqual([pictures!.family, pictures!.rows.map((row) => row.id), pictures!.chosen], ["picture", [1, 2], undefined]);
  const gif = act(now, { do: "end", ids: pictures!.fits("gif"), to: "gif" });
  assert.deepEqual([gif.rows.map((row) => row.to), groups(gif)[0]!.chosen], [["gif", "gif", null], "gif"]);
  const kept = act(gif, { do: "end", ids: groups(gif)[0]!.fits(null), to: null });
  assert.deepEqual([kept.rows.map((row) => row.to), groups(kept)[0]!.chosen, ready(kept)], [[null, null, null], null, []]);
});

test("a limit changes only an ending that cannot be fitted", () => {
  let now = act(desk(file("a", HEIC), file("b", PNG)), { do: "end", ids: [1], to: "gif" });
  now = act(now, { do: "limitAll", under: 1e6 });
  assert.deepEqual(now.rows.map((row) => result(row, now)), ["jpg", "png"]);
  assert.deepEqual(endings(now.rows[0]!, now), ["jpg", "png"]);
  assert.deepEqual(endings(now.rows[1]!, now), ["png", "jpg"]);
  assert.deepEqual(asked(ready(now), now), {
    wishes: [{ path: "a", to: "jpg", under: null, cut: null, without: [], looks: [], still: null }, { path: "b", to: "png", under: null, cut: null, without: [], looks: [], still: null }], allUnder: 1e6, taken: 0, folder: null,
  });
});

test("files that are ready or stay as they are take their part of a shared limit", () => {
  let now = act(desk(file("a", HEIC), file("b", PNG), file("c", DOC)), { do: "limitAll", under: 9e6 });
  now = act(now, { do: "begin", ids: [1] });
  now = act(now, { do: "news", news: { is: "done", place: 0, output: "a.jpg", also: null, bytes: 1e6, layers: 0, losses: [] } });
  now = act(now, { do: "over", ends: [] });
  assert.equal(asked(ready(now), now).taken, 6e6);
});

test("what nothing can be made of stays out of it", () => {
  const now = act(desk(file("a", DOC), file("b", null)), { do: "limitAll", under: 1e6 });
  assert.deepEqual(ready(now), []);
  assert.deepEqual(now.rows.map((row) => endings(row, now)), [["docx"], []]);
});

test("news reach the row they are about, even when others were removed", () => {
  let now = desk(file("a", HEIC), file("b", PNG), file("c", HEIC));
  now = act(now, { do: "begin", ids: [1, 3] });
  now = act(now, { do: "remove", id: 2 });
  now = act(now, { do: "remove", id: 3 });
  now = act(now, { do: "news", news: { is: "done", place: 1, output: "c.jpg", also: null, bytes: 9, layers: 0, losses: [] } });
  assert.deepEqual(now.rows.map((row) => [row.id, row.state.is]), [[1, "working"], [3, "done"]]);
  now = act(now, { do: "over", ends: [] });
  assert.deepEqual(now.rows.map((row) => row.state.is), ["waiting", "done"]);
  assert.deepEqual(ready(now).map((row) => row.id), [1]);
  assert.equal(act(now, { do: "end", ids: [3], to: "png" }).rows[1]!.state.is, "waiting");
});

test("layers that somebody leaves out go with the wish, until another ending is chosen", () => {
  let now = act(desk(file("a", HEIC)), { do: "without", id: 1, layers: ["Shadow"] });
  assert.deepEqual(asked(ready(now), now).wishes[0]!.without, ["Shadow"]);
  now = act(now, { do: "end", ids: [1], to: "png" });
  assert.deepEqual(asked(ready(now), now).wishes[0]!.without, []);
});

test("a video that becomes a picture is asked for the chosen ones, and only then", () => {
  const MOV: What = { ...DOC, ending: "mov", family: "video", offers: ["mp4", "gif", "jpg"], fits: ["mp4", "jpg"], usualWhenSmall: "mp4", sizes: ["jpg"], stills: ["jpg"] };
  const film = act(desk(file("a", MOV)), { do: "looked", looks: new Map([[1, { measures: { size: [1920, 1080], seconds: 108 }, picture: null }]]) });
  const as = (to: string, now = film) => act(now, { do: "end", ids: [1], to });
  const wish = (now: Desk) => asked(ready(now), now).wishes[0]!;
  assert.deepEqual([wish(as("jpg")).stills, wish(as("gif")).stills], [{ way: "one", at: null }, undefined]);
  const cut = { area: { left: 0, top: 0, width: 1, height: 1 }, size: [960, 540] as [number, number], isTold: true, rules: null };
  const chosen = (way: "several" | "sheet") => act(act(as("jpg"), { do: "cut", id: 1, cut }), { do: "stills", id: 1, stills: { ...BEST_ONE, way } });
  assert.deepEqual([wish(chosen("several")).stills, wish(chosen("several")).cut?.size], [{ way: "several", every: 5 }, [960, 540]]);
  assert.deepEqual([wish(chosen("sheet")).stills, wish(chosen("sheet")).cut], [{ way: "sheet", count: null, size: null }, null]);
  assert.equal(wish(as("mp4", chosen("several"))).cut, null);
});

test("a shared limit goes with the files it was for, and one file alone has its own", () => {
  const shared = act(desk(file("a", HEIC), file("b", PNG)), { do: "limitAll", under: 9 });
  assert.equal(act(shared, { do: "clear" }).allUnder, null);
  const alone = act(shared, { do: "remove", id: 1 });
  assert.equal(alone.allUnder, 9);
  assert.deepEqual([act(alone, { do: "limit", id: 2, under: 5 })].map((now) => [now.allUnder, now.rows[0]!.under]), [[null, 5]]);
});

test("a damaged file is not tried again, and is not marked as one that will change", () => {
  const begun = act(desk(file("a", HEIC), file("b", HEIC)), { do: "begin", ids: [1, 2] });
  const failed = (place: number, word: "damaged" | "disk") => ({ do: "news", news: { is: "failed", place, why: { word, bytes: null, detail: "" } } }) as const;
  const ended = act(act(begun, failed(0, "damaged")), failed(1, "disk"));
  assert.deepEqual(ready(ended).map((row) => row.id), [2]);
  assert.deepEqual(ended.rows.map((row) => willChange(row, ended)), [false, true]);
});

test("the endings stand as the converter orders them, behind the one the file has", () => {
  const film: What = { ...HEIC, ending: "mov", family: "video", offers: ["mp3", "mp4", "ogg", "mkv"], fits: [], usualWhenSmall: null, suggested: "mp4" };
  const now = desk(file("a", film));
  assert.deepEqual(endings(now.rows[0]!, now), ["mov", "mp3", "mp4", "ogg", "mkv"]);
});

test("a cut goes along where the ending can have one, and is enough to convert for", () => {
  const cut = { area: { left: 0, top: 0, width: 0.5, height: 1 }, size: [600, 600] as [number, number], isTold: true, rules: null };
  let now = act(desk(file("a", PNG)), { do: "cut", id: 1, cut });
  const { isTold: _, ...sent } = cut;
  assert.deepEqual(asked(ready(now), now).wishes, [{ path: "a", to: "png", under: null, cut: sent, without: [], looks: [], still: null }]);
  now = act(act(now, { do: "limit", id: 1, under: 1e5 }), { do: "end", ids: [1], to: "jpg" });
  assert.deepEqual([asked(ready(now), now).wishes[0]!.cut, asked(ready(now), now).wishes[0]!.under], [sent, 1e5]);
  const pdf = act(act(desk(file("a", { ...PNG, offers: ["pdf"] })), { do: "cut", id: 1, cut }), { do: "end", ids: [1], to: "pdf" });
  assert.equal(asked(pdf.rows, pdf).wishes[0]!.cut, null);
  assert.deepEqual(ready(act(now, { do: "end", ids: [1], to: null })).length, 1);
});

test("the rules of a form fill in the size, the limit and the ending", () => {
  const area = { left: 0, top: 0, width: 1, height: 1 };
  const now = act(desk(file("a", HEIC)), { do: "form", id: 1, rules: "600x600", form: { size: [600, 600], area, under: 24e4, ending: "png" } });
  assert.deepEqual(asked(ready(now), now).wishes, [{ path: "a", to: "png", under: 24e4, cut: { area, size: [600, 600], rules: "600x600" }, without: [], looks: [], still: null }]);
});

test("rules that were taken back leave nothing to convert, and rules that come too late change nothing", () => {
  const area = { left: 0, top: 0, width: 1, height: 1 };
  const rules: Act = { do: "form", id: 1, rules: "600x600 PNG", form: { size: [600, 600], area, under: null, ending: "png" } };
  const now = act(desk(file("a", PNG)), rules);
  assert.equal(ready(now).length, 1);
  assert.equal(ready(act(now, { do: "cut", id: 1, cut: null })).length, 0);
  const begun = act(desk(file("a", HEIC)), { do: "begin", ids: [1] });
  assert.deepEqual(act(begun, rules).rows, begun.rows);
});

test("an emptied list comes back as it was, until other files come", () => {
  const full = act(act(desk(file("a", HEIC), file("b", PNG)), { do: "end", ids: [2], to: "gif" }), { do: "limitAll", under: 2e6 });
  const empty = act(full, { do: "clear" });
  assert.equal(empty.rows.length, 0);
  assert.deepEqual(act(empty, { do: "bringBack" }), { ...full, before: null });
  assert.equal(act(empty, { do: "add", files: [] }).before?.rows.length, 2);
  const asked = act(empty, { do: "add", files: [file("c", PNG)], wantsTraces: true });
  assert.deepEqual([asked, act(asked, { do: "sawTraces" }), act(asked, { do: "add", files: [] })].map((now) => now.wantsTraces), [true, false, false]);
  assert.equal(act(empty, { do: "add", files: [file("c", PNG)] }).before, null);
});

test("a picture that stays whole keeps its result", () => {
  const done: News = { is: "done", place: 0, output: "a.jpg", also: null, bytes: 5, layers: 0, losses: [] };
  const over = act(act(desk(file("a", HEIC)), { do: "begin", ids: [1] }), { do: "over", ends: [done] });
  assert.equal(act(over, { do: "cut", id: 1, cut: null }).rows[0]!.state.is, "done");
});

test("one file is seen large, more are a list until one is opened", () => {
  const two = desk(file("a", HEIC), file("b", PNG));
  assert.equal(large(two), undefined);
  assert.equal(large(act(two, { do: "open", id: 2 }))!.id, 2);
  assert.equal(large(act(two, { do: "remove", id: 2 }))!.id, 1);
  assert.equal(large(act(act(two, { do: "open", id: 2 }), { do: "add", files: [file("c", PNG)] })), undefined);
});

test("sizes are read and told", () => {
  assert.deepEqual(["20", " 1,5 gb", "240 KB", "0", "-3", "a lot", "", "20 MB "].map(read), [2e7, 1.5e9, 2.4e5, null, null, null, null, 2e7]);
  assert.deepEqual([1, 2.4e5, 1.94e6, 2e7, 1.5e9].map((bytes) => told(bytes, "tr")), ["1 KB", "240 KB", "1,9 MB", "20 MB", "1,5 GB"]);
  assert.deepEqual([2.4e5, 1.94e6].map((bytes) => told(bytes, "fr")), ["240 Ko", "1,9 Mo"]);
  assert.equal(read("20 Mo"), 2e7);
  assert.deepEqual(length(3725.4), { hours: 1, minutes: 2, seconds: 5 });
});

test("a result that was told late is not lost", () => {
  const begun = act(desk(file("a", HEIC), file("b", HEIC)), { do: "begin", ids: [2, 1] });
  const done: News = { is: "done", place: 0, output: "D:/b.jpg", also: null, bytes: 5, layers: 0, losses: [] };
  assert.deepEqual(act(begun, { do: "over", ends: [done, { is: "stopped", place: 1 }] }).rows.map(({ state }) => state.is), ["waiting", "done"]);
});

test("a sound is drawn in every way that has a tick", () => {
  const looks = (now: Desk) => asked(now.rows, now).wishes[0]!.looks;
  const sound = act(desk(file("a", WAV)), { do: "end", ids: [1], to: "mp3" });
  assert.deepEqual([isDrawn(sound.rows[0]!, sound), looks(sound)], [false, []]);
  const drawn = act(sound, { do: "end", ids: [1], to: "png" });
  assert.deepEqual([isDrawn(drawn.rows[0]!, drawn), looks(drawn)], [true, [{ look: "map", name: "" }]]);
  const both = act(drawn, { do: "looks", id: 1, looks: ["map", "wave"] });
  assert.deepEqual(looks(both), [{ look: "map", name: "Map" }, { look: "wave", name: "Wave" }]);
  const none = act(both, { do: "looks", id: 1, looks: [] });
  assert.deepEqual([ready(both).length, ready(none).length], [1, 0]);
  const done: News = { is: "done", place: 0, output: "a.png", also: { output: "b.png", bytes: 2 }, bytes: 5, layers: 0, losses: [] };
  const over = act(act(both, { do: "begin", ids: [1] }), { do: "over", ends: [done] });
  assert.deepEqual([results(over.rows[0]!), results(both.rows[0]!), ready(over).length], [["a.png", "b.png"], [], 0]);
  assert.equal(ready(act(over, { do: "looks", id: 1, looks: ["wave"] })).length, 1);
});

test("subtitles are repaired only when somebody asks for it", () => {
  const now = desk(file("a", { ...DOC, ending: "srt", offers: ["vtt"], mends: true }));
  assert.deepEqual([ready(now).length, isRepaired(now.rows[0]!)], [0, false]);
  // Its own ending in the list means that it stays as it is.
  assert.equal(ready(act(now, { do: "end", ids: [1], to: "srt" })).length, 0);
  const asks = act(now, { do: "mend", id: 1 });
  assert.deepEqual([result(asks.rows[0]!, asks), ready(asks).length, isRepaired(asks.rows[0]!)], ["srt", 1, true]);
  assert.equal(asked(asks.rows, asks).wishes[0]!.to, "srt");
  assert.equal(ready(act(asks, { do: "end", ids: [1], to: null })).length, 0);
});

test("a limit is shown so that reading it gives the same again", () => {
  for (const language of ["en", "tr", "fr", "zh"]) {
    for (const bytes of [1_000, 999_999, 1_005_000, 1_049_000, 20_000_000, 1_234_567, 1_500_000_000, 1_234_567_890]) assert.equal(read(exact(bytes, language)), bytes);
  }
  assert.equal(exact(20_000_000, "en"), "20 MB");
  assert.equal(exact(1_049_000, "tr"), "1,049 MB");
  assert.equal(read("1.005 MB"), 1_005_000);
});

test("a folder is told without its last stroke", () => {
  assert.equal(folderOf("C:/a/b/cover.jpg"), "C:/a/b");
});
