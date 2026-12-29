import type { What } from "./bridge.ts";
import type { Trace } from "./traces.ts";

/** What can be told of every file of one kind. */
export interface Format {
  ending: string;
  family: What["family"];
  /** What it can become, the most useful first. */
  offers: string[];
  /** The endings in which it can be made to fit a size. */
  fits: string[];
  suggested: string | null;
  /** Whether hidden information can be taken out of such a file. */
  cleans: boolean;
}

/** What happens to the new files of one folder. */
export interface FolderRule {
  id: number;
  folder: string;
  kinds: string[];
  /** Null until it was chosen. */
  to: string | null;
  under: number | null;
  untold: Trace[];
  /** Null: in the same folder. */
  saveIn: string | null;
  isNamed: boolean;
  isOn: boolean;
}

export interface FolderState {
  id: number;
  made: number;
  /** Names of files that could not be converted. */
  failed: string[];
  /** So many files that it could convert were there before it began. */
  here: number;
  isWorking: boolean;
  isGone: boolean;
}

export interface Folders {
  rules: FolderRule[];
  states: FolderState[];
}

export const added = (rules: FolderRule[], folder: string): FolderRule => ({
  id: Math.max(0, ...rules.map(({ id }) => id)) + 1, folder, kinds: [], to: null, under: null, untold: [], saveIn: null, isNamed: false, isOn: true,
});

const chosen = (kinds: string[], formats: Format[]): Format[] => formats.filter(({ ending }) => kinds.includes(ending));

/** What all of these kinds can become. One of them may stay what it is while the others become it. */
export function targets(kinds: string[], formats: Format[]): string[] {
  const from = chosen(kinds, formats);
  const place = (to: string) => Math.min(...from.map(({ offers }) => offers.indexOf(to)).filter((at) => at >= 0));
  const all = [...new Set(from.flatMap(({ offers }) => offers))].filter((to) => from.every(({ ending, offers }) => ending === to || offers.includes(to)));
  return all.map((to) => ({ to, at: place(to) })).sort((one, other) => one.at - other.at).map(({ to }) => to);
}

export const canLimit = ({ kinds, to }: FolderRule, formats: Format[]): boolean => to !== null && chosen(kinds, formats).every(({ fits }) => fits.includes(to));

export const canClean = ({ to }: FolderRule, formats: Format[]): boolean => formats.some(({ ending, cleans }) => ending === to && cleans);

export const isReady = ({ kinds, to }: FolderRule): boolean => kinds.length > 0 && to !== null;

/** The rule with this change, without what does not go together with it. */
export function changed(rule: FolderRule, change: Partial<FolderRule>, formats: Format[]): FolderRule {
  const next = { ...rule, ...change };
  const can = targets(next.kinds, formats);
  if (next.to === null || !can.includes(next.to)) {
    const wish = chosen(next.kinds, formats).map(({ suggested }) => suggested).find((to) => to !== null && can.includes(to));
    next.to = wish ?? can[0] ?? null;
  }
  if (!canLimit(next, formats)) next.under = null;
  if (!canClean(next, formats)) next.untold = [];
  return next;
}

/** Kinds that go together with those that are chosen: all of them can become the same. */
export const joins = (kinds: string[], kind: string, formats: Format[]): boolean => kinds.length === 0 || kinds.includes(kind) || targets([...kinds, kind], formats).length > 0;
