/** The part of a picture that is kept, in shares of its width and height, as the converter takes it. */
export interface Area {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** What is held of an area: 0 is its left or upper edge, 1 the right or lower one, null neither. */
export type Grip = readonly [0 | 1 | null, 0 | 1 | null];
export const EDGES: readonly Grip[] = [[0, null], [1, null], [null, 0], [null, 1]];
export const CORNERS: readonly Grip[] = [[0, 0], [1, 0], [0, 1], [1, 1]];

export const WHOLE: Area = { left: 0, top: 0, width: 1, height: 1 };
export const isWhole = ({ width, height }: Area) => Math.min(width, height) > 0.9999;

const LEAST = 0.04;
const clamp = (value: number, least: number, most: number) => Math.min(Math.max(value, least), most);

export function move(area: Area, right: number, down: number): Area {
  return { ...area, left: clamp(area.left + right, 0, 1 - area.width), top: clamp(area.top + down, 0, 1 - area.height) };
}

/** Pulls what is held; the edges opposite to it stay. */
export function pull(area: Area, [side, end]: Grip, across: number, down: number): Area {
  const along = (start: number, length: number, held: 0 | 1 | null, by: number): [number, number] => {
    const least = Math.min(LEAST, length);
    if (held === null) return [start, length];
    if (held === 1) return [start, clamp(length + by, least, 1 - start)];
    const moved = clamp(start + by, 0, start + length - least);
    return [moved, start + length - moved];
  };
  const [[left, width], [top, height]] = [along(area.left, area.width, side, across), along(area.top, area.height, end, down)];
  return { left, top, width, height };
}

/** Pulls what is held in the same shape. What is opposite stays: the other corner, or the middle of the other edge. */
export function stretch(area: Area, [side, end]: Grip, across: number, down: number): Area {
  const shape = area.height / area.width;
  // The place that stays, from 0 at the left or upper edge to 1.
  const still = { x: side === null ? 0.5 : 1 - side, y: end === null ? 0.5 : 1 - end };
  const [x, y] = [area.left + area.width * still.x, area.top + area.height * still.y];
  const wide = side === null ? 0 : area.width + (side ? across : -across);
  const high = end === null ? 0 : area.height + (end ? down : -down);
  const room = (place: number, share: number) => Math.min(share > 0 ? place / share : Infinity, share < 1 ? (1 - place) / (1 - share) : Infinity);
  const most = Math.min(room(x, still.x), room(y, still.y) / shape);
  const width = clamp(Math.max(wide, high / shape), Math.min(LEAST, most), most);
  const height = width * shape;
  return { left: x - width * still.x, top: y - height * still.y, width, height };
}

/** Makes it larger or smaller around its middle. */
export function grow(area: Area, times: number): Area {
  const most = Math.min(1 / area.width, 1 / area.height);
  const factor = clamp(times, Math.min(LEAST / area.width, most), most);
  return around(area, area.width * factor, area.height * factor);
}

/** Gives it another shape, its height for each width, around its middle. Of a whole picture as much as can be stays, and heads are above. */
export function shaped(area: Area, shape: number): Area {
  const most = Math.min(1, 1 / shape);
  if (isWhole(area)) return { left: (1 - most) / 2, top: (1 - most * shape) / 3, width: most, height: most * shape };
  const width = Math.min(Math.sqrt((area.width * area.height) / shape), most);
  return around(area, width, width * shape);
}

const around = (area: Area, width: number, height: number): Area =>
  move({ left: area.left + (area.width - width) / 2, top: area.top + (area.height - height) / 2, width, height }, 0, 0);
