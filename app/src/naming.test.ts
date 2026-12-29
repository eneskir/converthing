import assert from "node:assert/strict";
import { test } from "node:test";

import type { FileInfo } from "./bridge.ts";
import { actNaming, allowed, EMPTY_NAMING, nameOf, type Naming, type NamingAct, renames } from "./naming.ts";

const file = (name: string, ending: string) => ({ path: `C:/a/${name}.${ending}`, name, ending }) as FileInfo;
const [SCAN, NOTES] = [file("scan0014", "pdf"), file("notes", "txt")];
const after = (...actions: NamingAct[]): Naming => actions.reduce(actNaming, EMPTY_NAMING);
const FOUND: NamingAct = { do: "found", found: { path: SCAN.path, proposal: { name: "Blue Mill - AB-128.pdf", source: "bill", texts: ["Blue Mill", "AB-128"] } } };
const NOTHING: NamingAct = { do: "found", found: { path: NOTES.path, proposal: null } };

test("a file gets the name that was found in it, and one without any stays as it is", () => {
  assert.deepEqual(renames([SCAN, NOTES], after(FOUND, NOTHING)), [{ path: SCAN.path, name: "Blue Mill - AB-128.pdf" }]);
  assert.deepEqual(nameOf(NOTES, after(NOTHING)), { stem: "notes", ending: "txt", isNew: false });
});

test("what somebody writes wins, and an empty name brings back what was found", () => {
  const typed = after(FOUND, NOTHING, { do: "type", path: SCAN.path, text: " Window repair " }, { do: "type", path: NOTES.path, text: "Garden" });
  assert.deepEqual(renames([SCAN, NOTES], typed).map(({ name }) => name), ["Window repair.pdf", "Garden.txt"]);
  const empty = actNaming(typed, { do: "type", path: SCAN.path, text: " " });
  assert.equal(nameOf(SCAN, empty).isNew, false);
  assert.equal(nameOf(SCAN, actNaming(empty, { do: "leave", path: SCAN.path })).stem, "Blue Mill - AB-128");
});

test("the old name written again changes nothing", () => {
  assert.deepEqual(renames([SCAN], after(FOUND, { do: "type", path: SCAN.path, text: "scan0014" })), []);
});

test("a wrong ending is put right with the name, and a dot in a name is no ending", () => {
  const wrong = file("IMG_1", "png");
  const found: NamingAct = { do: "found", found: { path: wrong.path, proposal: { name: "Plan 1.2.jpg", source: "title", texts: ["Plan 1.2"] } } };
  assert.deepEqual(nameOf(wrong, after(found)), { stem: "Plan 1.2", ending: "jpg", isNew: true });
});

test("no name has a sign that Windows forbids", () => {
  assert.equal(allowed('a/b\\c: "d"?'), "abc d");
});
