import { clock, readMoment } from "./stills.ts";

/** The seconds of a sound or a video that are kept; null: from its beginning, or to its end. */
export interface Stretch {
  from: number | null;
  to: number | null;
}

export const ALL_OF_IT: Stretch = { from: null, to: null };

export const isAll = ({ from, to }: Stretch) => from === null && to === null;

/** The shortest one that can be chosen, in seconds. */
const LEAST = 0.1;

const tenths = (second: number) => Math.round(second * 10) / 10;

/** The same with another beginning or end, which never pass each other. What reaches the ends of the file is not a choice. */
export function placed(stretch: Stretch, side: keyof Stretch, second: number, seconds: number): Stretch {
  if (side === "from") {
    const from = tenths(Math.max(0, Math.min(second, (stretch.to ?? seconds) - LEAST)));
    return { ...stretch, from: from > 0 ? from : null };
  }
  const to = tenths(Math.min(seconds, Math.max(second, (stretch.from ?? 0) + LEAST)));
  return { ...stretch, to: to < tenths(seconds) ? to : null };
}

/** What somebody wrote as its beginning or end; nothing when it would leave nothing of it. */
export function written(stretch: Stretch, side: keyof Stretch, text: string, seconds: number): Stretch | null {
  if (text === "") return { ...stretch, [side]: null };
  const second = readMoment(text, seconds);
  if (second === null) return null;
  const isLeft = side === "from" ? second <= (stretch.to ?? seconds) - LEAST + 1e-6 : second >= (stretch.from ?? 0) + LEAST - 1e-6;
  return isLeft ? placed(stretch, side, second, seconds) : null;
}

export const length = ({ from, to }: Stretch, seconds: number) => (to ?? seconds) - (from ?? 0);

/** How long it is, with tenths below a minute. */
export function lasting(stretch: Stretch, seconds: number, language: string, s: string): string {
  const long = tenths(length(stretch, seconds));
  return long < 60 ? `${long.toLocaleString(language)} ${s}` : clock(long, language);
}

/** What the converter is asked for. */
export const askedPart = ({ from, to }: Stretch): [number, number | null] => [from ?? 0, to];
