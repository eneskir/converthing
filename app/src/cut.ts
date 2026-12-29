import { type Area, grow, isWhole, shaped, WHOLE } from "./crop.ts";

/** Width and height in dots. */
export type Dots = [number, number];

/** What is kept of a picture, and how large that becomes. */
export interface Cut {
  area: Area;
  size: Dots;
  /** Whether somebody wrote the size. Then it holds while the area grows; else it is that of the area. */
  isTold: boolean;
  /** The rules somebody pasted, for what neither an area nor a size can tell. */
  rules: string | null;
}

/** A WebP can have no longer side. */
const MOST = 16_383;

/** Reads «1200» or «1200 x 800»; the first is the width. */
export function read(text: string): [number, number | null] | null {
  const found = /^\s*(\d{1,5})\s*(?:[x×*]\s*(\d{1,5})\s*)?(?:px|pixels?|piksel)?\s*$/i.exec(text);
  if (!found) return null;
  const [width, height] = [Number(found[1]), found[2] === undefined ? null : Number(found[2])];
  return [width, height ?? 1].every((side) => side > 0 && side <= MOST) ? [width, height] : null;
}

export const told = ([width, height]: Dots) => `${width} × ${height}`;

const side = (share: number, dots: number, scale = 1) => Math.max(1, Math.round(share * dots * scale));
const own = (area: Area, [width, height]: Dots): Dots => [side(area.width, width), side(area.height, height)];

/** A picture that stays as it is has no cut. */
const unlessWhole = (cut: Cut, photo: Dots): Cut | null => (isWhole(cut.area) && cut.size.join() === photo.join() ? null : cut);

/** The size somebody wrote. The area takes its shape. */
export function resized(cut: Cut | null, photo: Dots, [width, height]: [number, number | null]): Cut | null {
  const area = height === null ? (cut?.area ?? WHOLE) : shaped(cut?.area ?? WHOLE, (height * photo[0]) / (width * photo[1]));
  const [wide, tall] = own(area, photo);
  return unlessWhole({ area, size: [width, height ?? side(tall / wide, width)], isTold: true, rules: null }, photo);
}

/** Another area by hand: its size follows, as many times smaller or larger than the picture as before. */
export function reshaped(cut: Cut | null, photo: Dots, area: Area): Cut | null {
  const scale = cut?.isTold ? cut.size[0] / (cut.area.width * photo[0]) : 1;
  const size: Dots = [side(area.width, photo[0], scale), side(area.height, photo[1], scale)];
  return unlessWhole({ area, size, isTold: cut?.isTold ?? false, rules: cut?.rules ?? null }, photo);
}

/** More or less of the picture; a size somebody wrote stays. */
export function grown(cut: Cut | null, photo: Dots, times: number): Cut | null {
  const area = grow(cut?.area ?? WHOLE, times);
  return cut?.isTold ? { ...cut, area } : unlessWhole({ area, size: own(area, photo), isTold: false, rules: null }, photo);
}

export const times = ([width, height]: Dots, many: number): Dots => [width * many, height * many];

/** The size of the result when the picture is made larger first. A size somebody wrote stays. */
export const sizeOf = ({ size, isTold }: Cut, many: number): Dots => (isTold ? size : times(size, many));

/** Whether it has to be made up from fewer dots. */
export const isEnlarged = ({ area, size }: Cut, photo: Dots) => own(area, photo).some((dots, place) => size[place]! > dots + 1);
