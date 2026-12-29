import assert from "node:assert/strict";
import { test } from "node:test";

import { ALL_OF_IT, askedPart, isAll, lasting, placed, written } from "./stretch.ts";

test("beginning and end never pass each other, and the ends of the file are no choice", () => {
  const part = placed(placed(ALL_OF_IT, "from", 12.44, 108), "to", 38.1, 108);
  assert.deepEqual(part, { from: 12.4, to: 38.1 });
  assert.deepEqual(placed(part, "from", 90, 108), { from: 38, to: 38.1 });
  assert.deepEqual(placed(part, "to", 3, 108), { from: 12.4, to: 12.5 });
  assert.ok(isAll(placed(placed(part, "from", -4, 108), "to", 400, 108)));
  assert.deepEqual(askedPart(part), [12.4, 38.1]);
  assert.deepEqual(askedPart({ from: null, to: 5 }), [0, 5]);
});

test("what is written is taken when something is left between", () => {
  assert.deepEqual(written({ from: null, to: 38.1 }, "from", "0:12,4", 108), { from: 12.4, to: 38.1 });
  assert.equal(written({ from: null, to: 38.1 }, "from", "0:40", 108), null);
  assert.equal(written({ from: 5, to: null }, "to", "5", 108), null);
  assert.equal(written(ALL_OF_IT, "to", "2:00", 108), null);
  assert.equal(written(ALL_OF_IT, "to", "soon", 108), null);
  assert.deepEqual(written({ from: 5, to: 9 }, "to", "", 108), { from: 5, to: null });
});

test("its length has tenths while it is short", () => {
  assert.equal(lasting({ from: 12.4, to: 38.1 }, 108, "tr", "sn"), "25,7 sn");
  assert.equal(lasting(ALL_OF_IT, 108, "en", "s"), "1:48");
});
