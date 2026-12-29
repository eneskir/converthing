import { actMany, changeChosen, type Item, type Many, type ManyAct, NONE, type Own, wish } from "./many.ts";

/** A picture on its way into the one video. */
export interface Slide extends Item {
  /** How long it is seen, or null when that is as long as the others. */
  seconds: number | null;
}

export interface Sound {
  path: string;
  /** Null when nobody can tell how long it is. */
  seconds: number | null;
}

export interface Show extends Many<Slide> {
  /** How long each picture is seen that has no time of its own; null: as long as is usual, or as the sound lets it. */
  each: number | null;
  sound: Sound | null;
}

export const EMPTY_SHOW: Show = { ...NONE, each: null, sound: null };

export type ShowAct =
  | ManyAct
  /** How long the chosen pictures are seen. */
  | { do: "last"; seconds: number | null }
  | { do: "each"; seconds: number | null }
  | { do: "sound"; sound: Sound | null };

const OWN: Own<Show> = { empty: EMPTY_SHOW, leaf: ({ id, row }) => ({ id, row, seconds: null }) };

export function actShow(show: Show, action: ShowAct): Show {
  switch (action.do) {
    case "last":
      return changeChosen(show, (slide) => (slide.seconds === action.seconds ? slide : { ...slide, seconds: action.seconds }));
    case "each":
      return wish(show, { each: action.seconds });
    case "sound":
      return wish(show, { sound: action.sound });
    default:
      return actMany(show, action, OWN);
  }
}

const USUAL = 3;
/** The converter shows no picture for a shorter time. */
const LEAST = 0.01;

const sum = (times: number[]) => times.reduce((all, time) => all + time, 0);

/** How long a picture is seen that has no time of its own: they share what the sound has left. As in the converter. */
export function usual({ leaves, each, sound }: Show): number {
  const own = leaves.flatMap(({ seconds }) => seconds ?? []);
  const share = ((sound?.seconds ?? 0) - sum(own)) / (leaves.length - own.length);
  return each ?? (Number.isFinite(share) && share > LEAST ? share : USUAL);
}

/** How long each picture is seen. The last one waits for the end of the sound. */
export function times(show: Show): number[] {
  const rest = usual(show);
  const all = show.leaves.map(({ seconds }) => Math.max(seconds ?? rest, LEAST));
  const left = (show.sound?.seconds ?? 0) - sum(all);
  return left > 0 && all.length > 0 ? all.with(-1, all.at(-1)! + left) : all;
}

export const whole = (show: Show): number => sum(times(show));

/** The time that all chosen pictures have for themselves; null when they have none, undefined when they differ. */
export function ofChosen({ leaves, chosen }: Show): number | null | undefined {
  const all = new Set(leaves.filter(({ id }) => chosen.includes(id)).map(({ seconds }) => seconds));
  return all.size > 1 ? undefined : ([...all][0] ?? null);
}
