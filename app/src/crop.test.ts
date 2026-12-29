import assert from "node:assert/strict";
import { test } from "node:test";

import { type Area, CORNERS, EDGES, grow, move, pull, shaped, stretch, WHOLE } from "./crop.ts";
import { type Dots, grown, isEnlarged, read, reshaped, resized } from "./cut.ts";

const AREA: Area = { left: 0.2, top: 0.1, width: 0.5, height: 0.6 };
const near = (is: Area, left: number, top: number, width: number, height: number) => {
  const wanted = { left, top, width, height };
  for (const [name, value] of Object.entries(wanted)) assert.ok(Math.abs(is[name as keyof Area] - value) < 1e-9, `${name}: ${JSON.stringify(is)}`);
};

test("it moves as far as the edge", () => {
  near(move(AREA, 0.1, 0.1), 0.3, 0.2, 0.5, 0.6);
  near(move(AREA, 5, -5), 0.5, 0, 0.5, 0.6);
});

test("a pulled corner leaves the opposite one where it is", () => {
  near(stretch(AREA, [1, 1], 0.1, 0), 0.2, 0.1, 0.6, 0.72);
  near(stretch(AREA, [0, 0], 0.25, 0.3), 0.45, 0.4, 0.25, 0.3);
  near(stretch(AREA, [1, 1], 9, 9), 0.2, 0.1, 0.75, 0.9);
});

test("an edge pulled in the same shape leaves the middle of the opposite one where it is", () => {
  near(stretch(AREA, [1, null], -0.25, 0), 0.2, 0.25, 0.25, 0.3);
  near(stretch(AREA, [null, 0], 0, 0.3), 0.325, 0.4, 0.25, 0.3);
  near(stretch(AREA, [1, null], 9, 0), 0.2, 0, 2 / 3, 0.8);
});

test("a corner or an edge is pulled freely, and never past another edge", () => {
  near(pull(AREA, [1, 1], 0.1, -0.3), 0.2, 0.1, 0.6, 0.3);
  near(pull(AREA, [0, null], 0.1, 0.9), 0.3, 0.1, 0.4, 0.6);
  near(pull(AREA, [null, 0], 0.9, -9), 0.2, 0, 0.5, 0.7);
  near(pull(AREA, [0, 1], 9, -9), 0.66, 0.1, 0.04, 0.04);
  let seed = 11;
  const chance = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
  let area = WHOLE;
  for (let round = 0; round < 20_000; round += 1) {
    area = pull(area, [...CORNERS, ...EDGES][round % 8]!, chance() * 3 - 1.5, chance() * 3 - 1.5);
    assert.ok(area.left >= -1e-9 && area.top >= -1e-9 && area.left + area.width <= 1 + 1e-9 && area.top + area.height <= 1 + 1e-9 && area.width > 0.039 && area.height > 0.039, JSON.stringify(area));
  }
});

const PHOTO: Dots = [4000, 3000];

test("a size is read", () => {
  assert.deepEqual(["600x600", " 1200 × 800 px", "1200", "35 x 45 mm", "0", "600x", "99999x1"].map(read), [[600, 600], [1200, 800], [1200, null], null, null, null, null]);
});

test("the size follows the box, and the box the size", () => {
  const pulled = reshaped(null, PHOTO, { left: 0, top: 0, width: 0.5, height: 1 })!;
  assert.deepEqual([pulled.size, pulled.isTold], [[2000, 3000], false]);
  assert.equal(reshaped(pulled, PHOTO, WHOLE), null);
  const square = resized(null, PHOTO, [600, 600])!;
  near(square.area, 0.125, 0, 0.75, 1);
  assert.deepEqual(reshaped(square, PHOTO, { ...square.area, width: 0.375 })!.size, [300, 600]);
  assert.deepEqual(resized(null, PHOTO, [1200, null]), { area: WHOLE, size: [1200, 900], isTold: true, rules: null });
  assert.deepEqual(resized(pulled, PHOTO, [1000, null])!.size, [1000, 1500]);
  assert.equal(resized(null, PHOTO, [4000, 3000]), null);
  near(shaped({ left: 0.8, top: 0.8, width: 0.2, height: 0.2 }, 4), 0.85, 0.6, 0.1, 0.4);
});

test("more or less of the picture keeps the size somebody wrote", () => {
  assert.deepEqual(grown(null, PHOTO, 0.5)!.size, [2000, 1500]);
  assert.equal(grown(null, PHOTO, 2), null);
  const square = grown(resized(null, PHOTO, [600, 600]), PHOTO, 0.1)!;
  assert.deepEqual([square.size, isEnlarged(square, PHOTO)], [[600, 600], true]);
});

test("it grows around its middle", () => {
  near(grow(AREA, 0.5), 0.325, 0.25, 0.25, 0.3);
  near(grow(AREA, 9), 1 / 30, 0, 5 / 6, 1);
});

test("whatever is done, it stays inside and keeps its shape", () => {
  let seed = 7;
  const chance = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
  for (let round = 0; round < 20_000; round += 1) {
    const shape = 0.2 + chance() * 3;
    const width = Math.min(0.05 + chance() * 0.9, 1 / shape);
    let area: Area = move({ left: chance(), top: chance(), width, height: width * shape }, 0, 0);
    for (let step = 0; step < 4; step += 1) {
      const [across, down] = [chance() * 3 - 1.5, chance() * 3 - 1.5];
      area = [move(area, across, down), stretch(area, [...CORNERS, ...EDGES][round % 8]!, across, down), grow(area, chance() * 3)][Math.floor(chance() * 3)]!;
      const { left, top, width: wide, height } = area;
      assert.ok(left >= -1e-9 && top >= -1e-9 && left + wide <= 1 + 1e-9 && top + height <= 1 + 1e-9 && wide > 0, JSON.stringify(area));
      assert.ok(Math.abs(height / wide - shape) < 1e-6 * shape, `${height / wide} is not ${shape}`);
    }
  }
});
