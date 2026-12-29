import assert from "node:assert/strict";
import { test } from "node:test";

import type { FileInfo, News, Reason, What } from "./bridge.ts";
import { isRefused, isShut } from "./locked.ts";
import { act, asked as askedWith, type Desk, EMPTY, groups, lacksPassword, ready, type Row } from "./rows.ts";

const RAR: What = {
  ending: "rar", family: "archive", isNamedRight: true, offers: ["folder", "zip", "7z"], fits: [], usualWhenSmall: null, suggested: "folder", sizes: [], hasPages: false, canBeStraightened: false, isLocked: true,
};
const SECRET = "tulip-under-glass";
const file = (path: string, isLocked: boolean): FileInfo => ({ path, name: path, ending: "rar", bytes: 5e6, what: { ...RAR, isLocked } });
const desk = (...files: FileInfo[]): Desk => act(EMPTY, { do: "add", files });
const asked = (rows: Row[], now: Desk) => askedWith(rows, now, { map: "Map", wave: "Wave" });
const type = (now: Desk, password: string, id = 1) => act(now, { do: "password", id, password });
const failed = (word: Reason): News => ({ is: "failed", place: 0, why: { word, bytes: null, detail: "" } });
const end = (now: Desk, id: number, news: News) => act(act(now, { do: "begin", ids: [id] }), { do: "over", ends: [news] });
const ids = (rows: Row[]) => rows.map((row) => row.id);
const holds = (thing: unknown) => JSON.stringify(thing).includes(SECRET);

test("a locked file is left out until its password is typed", () => {
  const now = desk(file("a", true), file("b", false));
  assert.deepEqual(now.rows.map((row) => row.password), ["", null]);
  assert.deepEqual([ids(ready(now)), now.rows.map((row) => lacksPassword(row, now))], [[2], [true, false]]);
  const typed = type(now, SECRET);
  assert.deepEqual([ids(ready(typed)), lacksPassword(typed.rows[0]!, typed)], [[1, 2], false]);
  assert.deepEqual(asked(ready(typed), typed).wishes.map((wish) => wish.password), [SECRET, undefined]);
});

test("a locked file that stays as it is needs no password", () => {
  const now = act(desk(file("a", true)), { do: "end", ids: [1], to: "rar" });
  assert.deepEqual([lacksPassword(now.rows[0]!, now), ready(now)], [false, []]);
});

test("a wrong password stays to be mended, and is not tried twice", () => {
  const wrong = end(type(desk(file("a", true)), SECRET), 1, failed("wrongPassword"));
  const [row] = wrong.rows;
  assert.deepEqual([row!.password, isRefused(row!.state), isShut(row!), ready(wrong)], [SECRET, true, true, []]);
  assert.deepEqual(groups(wrong)[0]!.chosen, "folder");
  const mended = type(wrong, `${SECRET}!`);
  assert.deepEqual([isRefused(mended.rows[0]!.state), ids(ready(mended))], [false, [1]]);
});

test("a lock that only shows on the way asks for its password from then on", () => {
  const now = desk(file("a", false));
  const told = act(act(now, { do: "begin", ids: [1] }), { do: "news", news: failed("lockedArchive") });
  for (const found of [told, end(now, 1, failed("lockedArchive"))]) {
    assert.deepEqual([found.rows[0]!.password, ready(found)], ["", []]);
    assert.deepEqual(ids(ready(type(found, SECRET))), [1]);
  }
  assert.equal(end(now, 1, failed("damaged")).rows[0]!.password, null);
});

test("a password is gone with its file", () => {
  const typed = type(desk(file("a", true), file("b", false)), SECRET);
  assert.ok(holds(typed));
  assert.ok(!holds(act(typed, { do: "remove", id: 1 })));
  const emptied = act(typed, { do: "clear" });
  assert.ok(!holds(emptied));
  assert.deepEqual(act(emptied, { do: "bringBack" }).rows.map((row) => row.password), ["", null]);
});

test("a password is told to the converter alone, for the one file", async () => {
  Object.assign(globalThis, { location: { search: "" } });
  const { fake } = await import("./fake.ts");
  const path = "C:/Users/someone/Pictures/contract-files.rar";
  let now = type(act(EMPTY, { do: "add", files: [...await fake.files([path]), file("b", false)] }), SECRET);
  const wanted = asked(ready(now), now);
  assert.ok(!holds({ ...wanted, wishes: wanted.wishes.map(({ password: _, ...wish }) => wish) }));
  assert.ok(!holds(wanted.wishes[1]));
  now = act(now, { do: "begin", ids: ids(ready(now)) });
  const told: News[] = [];
  const ends = await fake.convert(wanted, (news) => { told.push(news); now = act(now, { do: "news", news }); });
  now = act(now, { do: "over", ends });
  assert.ok(isRefused(now.rows[0]!.state));
  assert.ok(!holds([told, ends, await fake.settings(), await fake.history(), await fake.slips()]));
  assert.ok(!holds(now.rows.map(({ password: _, ...row }) => row)));
});
