import { useEffect, useLayoutEffect, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import type { Dots } from "./cut.ts";
import { hands, inSight, keeper } from "./stills.ts";
import type { Sheet } from "./stillsBridge.ts";
import { askedPart, isAll, type Stretch } from "./stretch.ts";

/** The longest side of the large picture in dots. */
const LARGE = 1600;
/** Of a small one: twice the size it is shown in, for sharp screens. */
const SMALL = 360;

const release = (value: unknown) => {
  const address = typeof value === "object" && value !== null && "picture" in value ? value.picture : value;
  if (typeof address === "string") URL.revokeObjectURL(address);
};
const keep = keeper(500, release);
const keepLarge = keeper(40, release);
const later = hands(3);

/** Undefined while nobody knows yet, null when it cannot be told. */
type Answer<T> = T | null | undefined;

/** What `make` gives for this key; nothing is asked without one. */
function useKept<T>(key: string | null, make: () => Promise<T>): Answer<T> {
  const [found, setFound] = useState<{ key: string; answer: T | null }>();
  useEffect(() => {
    if (key === null) return undefined;
    let isHere = true;
    void keep(key, make).catch(() => null).then((answer) => { if (isHere) setFound({ key, answer }); });
    return () => { isHere = false; };
  }, [key]);
  return found?.key === key ? found.answer : undefined;
}

/** The second and the picture that the converter takes when nobody chose one. */
export const useBest = (bridge: Bridge, path: string, isWanted: boolean) =>
  useKept(isWanted ? `best ${path}` : null, () => bridge.stills.best(path, LARGE));

export const useCount = (bridge: Bridge, path: string, every: number | null, stretch: Stretch) =>
  useKept(every === null ? null : `count ${every} ${stretch.from} ${stretch.to} ${path}`, () => bridge.stills.count(path, every!, isAll(stretch) ? null : askedPart(stretch)));

/** The sheet with its size, and how far the work on it is. */
export function useSheet(bridge: Bridge, path: string, count: number | null, isWanted: boolean): { sheet: Answer<Sheet & { size: Dots }>; done: number } {
  const [done, setDone] = useState(0);
  const sheet = useKept(isWanted ? `sheet ${count} ${path}` : null, async () => {
    setDone(0);
    const made = await bridge.stills.sheet(path, count, setDone);
    const image = new Image();
    image.src = made.picture;
    await image.decode();
    return { ...made, size: [image.naturalWidth, image.naturalHeight] as Dots };
  });
  return { sheet, done };
}

/** A small picture, once those that were asked for later are there. */
export function useSmall(bridge: Bridge, path: string, second: number): Answer<string> {
  const leaves = useRef<AbortController>(null);
  useEffect(() => {
    const leaving = new AbortController();
    leaves.current = leaving;
    return () => leaving.abort();
  }, [path, second]);
  return useKept(`${second} ${path}`, () => later(() => bridge.stills.at(path, second, SMALL), leaves.current!.signal));
}

/** The large picture of a second. While that changes, the newest one that is there. */
export function useLarge(bridge: Bridge, path: string, second: number | null): string | undefined {
  const [shown, setShown] = useState<string>();
  const wanted = useRef(second);
  const isBusy = useRef(false);
  const isHere = useRef(false);
  wanted.current = second;
  useEffect(() => {
    isHere.current = true;
    return () => { isHere.current = false; };
  }, []);
  useEffect(() => {
    const go = async () => {
      isBusy.current = true;
      for (let asked: number | null = null; isHere.current && wanted.current !== null && wanted.current !== asked;) {
        const now = (asked = wanted.current);
        const picture = await keepLarge(`${now} ${path}`, () => bridge.stills.at(path, now, LARGE)).catch(() => undefined);
        if (isHere.current && picture) setShown(picture);
      }
      isBusy.current = false;
    };
    if (!isBusy.current) void go();
  }, [bridge, path, second]);
  return shown;
}

/** Which of so many places of a grid are to be drawn, and the room for those above and below. */
export function useInSight(list: React.RefObject<HTMLUListElement | null>, count: number, ratio: number) {
  const [sight, setSight] = useState({ from: 0, to: 0, above: 0, below: 0 });
  useLayoutEffect(() => {
    const grid = list.current!;
    const look = () => {
      const { gridTemplateColumns, rowGap, paddingTop } = getComputedStyle(grid);
      const columns = gridTemplateColumns.split(" ");
      const pitch = parseFloat(columns[0]!) / ratio + WORDS + parseFloat(rowGap);
      const [first, end] = inSight({ top: grid.scrollTop - parseFloat(paddingTop), height: grid.clientHeight, pitch, columns: columns.length, count });
      const [from, to] = [first * columns.length, Math.min(count, end * columns.length)];
      const [above, below] = [first, Math.ceil(count / columns.length) - end].map((rows) => Math.max(0, rows * pitch - parseFloat(rowGap))) as [number, number];
      setSight((old) => (old.from === from && old.to === to && old.above === above && old.below === below ? old : { from, to, above, below }));
    };
    look();
    const watcher = new ResizeObserver(look);
    watcher.observe(grid);
    grid.addEventListener("scroll", look, { passive: true });
    return () => {
      watcher.disconnect();
      grid.removeEventListener("scroll", look);
    };
  }, [list, count, ratio]);
  return sight;
}

/** The time below a picture and the gap before it, as in the style. */
const WORDS = 26;
