import assert from "node:assert/strict";
import { test } from "node:test";

import { added, canLimit, changed, type Format, isReady, joins, targets } from "./folders.ts";

const format = (ending: string, offers: string[], fits: string[], suggested: string | null = null, cleans = true): Format => ({ ending, family: "picture", offers, fits, suggested, cleans });
const FORMATS = [
  format("png", ["jpg", "webp", "pdf"], ["jpg", "webp", "png"]), format("webp", ["jpg", "png", "pdf"], ["jpg", "webp"]), format("heic", ["jpg", "png"], ["jpg"], "jpg"),
  format("jpg", ["png", "webp", "pdf"], ["jpg", "webp"]), format("pdf", ["png", "docx"], ["pdf"], null, false), format("wav", ["mp3"], [], "mp3"), format("mp3", ["wav"], [], null),
];
const NEW = added([], "C:/a");

test("several kinds get only what all of them can become", () => {
  assert.deepEqual(targets(["png", "webp"], FORMATS), ["jpg", "webp", "png", "pdf"]);
  assert.deepEqual(targets(["png", "heic"], FORMATS), ["jpg", "png"]);
  assert.deepEqual(targets(["png", "wav"], FORMATS), []);
  assert.deepEqual(targets([], FORMATS), []);
});

test("a new rule is not ready until it knows its kinds, and then it gets the usual result", () => {
  assert.equal(isReady(NEW), false);
  const rule = changed(NEW, { kinds: ["heic"] }, FORMATS);
  assert.deepEqual([rule.to, isReady(rule)], ["jpg", true]);
});

test("a choice that another one makes impossible goes with it", () => {
  const rule = changed(NEW, { kinds: ["png"], to: "webp", under: 2e6, untold: ["place"] }, FORMATS);
  assert.deepEqual([rule.to, rule.under, rule.untold], ["webp", 2e6, ["place"]]);
  const other = changed(rule, { kinds: ["png", "heic"] }, FORMATS);
  assert.deepEqual([other.to, other.under], ["jpg", 2e6]);
  const paper = changed(rule, { to: "pdf" }, FORMATS);
  assert.deepEqual([paper.under, paper.untold], [null, []]);
  assert.equal(canLimit(paper, FORMATS), false);
  assert.equal(changed(rule, { kinds: [] }, FORMATS).to, null);
});

test("a kind that has nothing in common with the chosen ones cannot join them", () => {
  assert.ok(joins([], "wav", FORMATS) && joins(["png"], "heic", FORMATS) && joins(["wav"], "wav", FORMATS));
  assert.equal(joins(["png"], "wav", FORMATS), false);
});

test("every folder has a number of its own", () => {
  const rules = [{ ...NEW, id: 4 }, { ...NEW, id: 2 }];
  assert.equal(added(rules, "C:/b").id, 5);
});
