import type { Dots } from "./cut.ts";

/** Which pictures come out of a video: a single one, one every few seconds, many small ones on one sheet, or one that moves. */
export const WAYS = ["one", "several", "sheet", "moving"] as const;
export type Way = (typeof WAYS)[number];

/** What is chosen for a video that becomes a picture. */
export interface Stills {
  way: Way;
  /** The second of the single one, or null for the one that shows best what is in the video. */
  at: number | null;
  /** The seconds from one of several to the next, or null for as many pictures as are seen at a glance. */
  every: number | null;
  /** How many stand on the sheet, or null for as many as suit the video. */
  count: number | null;
  /** The size somebody wrote for the sheet, or null for its own. */
  size: [number, number | null] | null;
}

export const BEST_ONE: Stills = { way: "one", at: null, every: null, count: null, size: null };

/** What the converter is asked for. */
export type AskedStills =
  | { way: "one"; at: number | null }
  | { way: "several"; every: number }
  | { way: "sheet"; count: number | null; size: [number, number | null] | null }
  | { way: "moving" };

export function asked(stills: Stills, seconds: number): AskedStills {
  switch (stills.way) {
    case "one":
      return { way: "one", at: stills.at };
    case "several":
      return { way: "several", every: every(stills, seconds) };
    case "sheet":
      return { way: "sheet", count: stills.count, size: stills.size };
    case "moving":
      return { way: "moving" };
  }
}

/** The last second there is a picture of, in tenths: later than the end there is none. */
export const last = (seconds: number) => Math.floor(seconds * 10 + 1e-6) / 10;

const within = (second: number, seconds: number) => Math.min(last(seconds), Math.max(0, Math.round(second * 10) / 10));

const STEPS = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];
const AT_A_GLANCE = 30;

export const every = ({ every }: Stills, seconds: number): number => every ?? STEPS.find((step) => seconds / step <= AT_A_GLANCE) ?? 3600;

const SHORT = 20;

/** Where a key leads from this second; null for a key that leads nowhere. */
export function moved(from: number, seconds: number, key: string, isFar: boolean): number | null {
  const step = (seconds < SHORT ? 0.1 : 1) * (isFar ? 10 : 1);
  const to = {
    ArrowLeft: from - step, ArrowDown: from - step, ArrowRight: from + step, ArrowUp: from + step,
    PageDown: from - 10 * step, PageUp: from + 10 * step, Home: 0, End: seconds,
  }[key];
  return to === undefined ? null : within(to, seconds);
}

/** The second at this share of a strip that is so many dots wide. Tenths only where a hand can hit them. */
export function pulled(share: number, seconds: number, width: number): number {
  const second = Math.min(1, Math.max(0, share)) * seconds;
  return within(seconds > width / 2 ? Math.round(second) : second, seconds);
}

/** As players show it: «1:02:03», «0:42», and with a tenth where it has one, «0:42.4». */
export function clock(second: number, language: string): string {
  const tenths = Math.floor(second * 10 + 1e-6);
  const [whole, tenth] = [Math.floor(tenths / 10), tenths % 10];
  const [hours, minutes, seconds] = [Math.floor(whole / 3600), Math.floor(whole / 60) % 60, whole % 60];
  const two = (number: number) => String(number).padStart(2, "0");
  const point = (0.1).toLocaleString(language).charAt(1);
  return `${hours > 0 ? `${hours}:${two(minutes)}` : minutes}:${two(seconds)}${tenth > 0 ? point + tenth : ""}`;
}

/** The same without tenths. */
export const plainClock = (second: number, language: string): string => clock(Math.floor(second + 1e-6), language);

const NUMBER = /^(?:(?:(\d{1,3}):)?([0-5]?\d):(?=[0-5]?\d(?:\D|$)))?(\d{1,6}(?:[.,]\d+)?)\s*(?:s\p{L}*\.?|秒)?$/iu;

/** Reads «42», «42 s», «0:42,4» or «1:02:03». */
function read(text: string): number | null {
  const found = NUMBER.exec(text.trim());
  if (!found) return null;
  const [, hours = 0, minutes = 0, seconds] = found;
  return Number(hours) * 3600 + Number(minutes) * 60 + Number(seconds!.replace(",", "."));
}

/** A moment that somebody wrote, if the video lasts so long: the length on the screen is a rounded one. */
export function readMoment(text: string, seconds: number): number | null {
  const second = read(text);
  return second !== null && second <= Math.max(seconds, Math.round(seconds)) ? within(second, seconds) : null;
}

const LEAST = 0.1;

/** The time between two pictures that somebody wrote. */
export function readEvery(text: string): number | null {
  const second = read(text);
  return second !== null && second >= LEAST ? second : null;
}

export const MOST_ON_A_SHEET = 100;

export function readCount(text: string): number | null {
  const count = /^\s*\d{1,3}\s*$/.test(text) ? Number(text) : 0;
  return count > 0 && count <= MOST_ON_A_SHEET ? count : null;
}

/** The size a sheet gets when somebody writes this one: it stays whole, so it has its own shape. */
export function fitted([width, height]: Dots, [wide, high]: [number, number | null]): Dots {
  const scale = Math.min(wide / width, (high ?? Infinity) / height);
  return [Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale))];
}

/** Which rows of a long grid are in sight, and one more each way. */
export function inSight({ top, height, pitch, columns, count }: { top: number; height: number; pitch: number; columns: number; count: number }): [number, number] {
  const rows = Math.ceil(count / columns);
  const first = Math.min(rows, Math.max(0, Math.floor(top / pitch) - 1));
  return [first, Math.min(rows, Math.max(first, Math.ceil((top + height) / pitch) + 1))];
}

/** Does so many things at a time, what was asked for last first. What nobody waits for any more fails before it is begun. */
export function hands(free: number) {
  interface Task { signal: AbortSignal; begin: () => void }
  const waiting: Task[] = [];
  /** What was asked for together keeps its order. */
  let together: Task[] = [];
  const next = () => {
    waiting.unshift(...together);
    together = [];
    while (free > 0 && waiting.length > 0) {
      const { signal, begin } = waiting.shift()!;
      if (signal.aborted) continue;
      free -= 1;
      begin();
    }
  };
  return <T>(work: () => Promise<T>, signal: AbortSignal): Promise<T> =>
    new Promise((done, failed) => {
      const leave = () => failed(new Error("nobody waits for it"));
      const begin = () => {
        signal.removeEventListener("abort", leave);
        void work().then(done, failed).finally(() => { free += 1; next(); });
      };
      signal.addEventListener("abort", leave, { once: true });
      together.push({ signal, begin });
      queueMicrotask(next);
    });
}

/** Keeps the newest answers, so that nothing is worked out twice; a failure is tried again. */
export function keeper(most: number, drop: (value: unknown) => void) {
  const all = new Map<string, Promise<unknown>>();
  return <T>(key: string, make: () => Promise<T>): Promise<T> => {
    const known = all.get(key) as Promise<T> | undefined;
    const answer = known ?? make();
    all.delete(key);
    all.set(key, answer);
    if (!known) answer.catch(() => { if (all.get(key) === answer) all.delete(key); });
    if (all.size > most) {
      const [oldest, value] = all.entries().next().value!;
      all.delete(oldest);
      value.then(drop, () => undefined);
    }
    return answer;
  };
}
