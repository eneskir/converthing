import assert from "node:assert/strict";
import { test } from "node:test";

import type { Row } from "./rows.ts";
import { dated, lines, mayBeMarked, type Told, unexpected } from "./traces.ts";

const PLACE: Told = { trace: "place", group: "personal", value: "46.2, 6.1" };
const TITLE: Told = { trace: "title", group: "content", value: "Lake" };
const row = (told: Told[] | null, untold: string[] = []) => ({ told, untold }) as unknown as Row;

test("one file says what it tells, several say how many of them do", () => {
  assert.deepEqual(lines([row([TITLE, PLACE], ["place"])]), [{ ...PLACE, files: 1, isOut: true }, { ...TITLE, files: 1, isOut: false }]);
  const several = lines([row([PLACE], ["place"]), row([PLACE, TITLE]), row(null)]);
  assert.deepEqual(several, [{ ...PLACE, value: "", files: 2, isOut: false }, { ...TITLE, value: "", files: 1, isOut: false }]);
  assert.deepEqual(lines([row([]), row(null)]), []);
});

test("what is least expected comes first", () => {
  assert.equal(unexpected([TITLE, PLACE]), "place");
  assert.equal(unexpected([TITLE]), undefined);
  assert.equal(mayBeMarked([PLACE]), false);
  assert.equal(mayBeMarked([{ trace: "prompt" }]), true);
});

test("dates are written as people do, and nothing else is touched", () => {
  assert.match(dated("2026:08:12 14:31:05", "en"), /Aug 12, 2026.*2:31/);
  assert.match(dated("D:20260812143105+02'00'", "en"), /Aug 12, 2026.*2:31/);
  assert.equal(dated("2026-08-12", "en"), "Aug 12, 2026");
  for (const odd of ["", "2026:13:40 10:00", "last summer", "0000:00:00 00:00:00"]) assert.equal(dated(odd, "en"), odd);
});
