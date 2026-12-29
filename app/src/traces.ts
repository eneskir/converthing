import type { Row } from "./rows.ts";

const PERSONAL = ["place", "date", "author", "faces", "serial", "folders"] as const;
const MAKING = ["camera", "program", "aiLabel", "prompt", "generation", "credentials", "signature", "history", "versions", "preview"] as const;
/** What a file can tell beside what it shows, as the converter names it. */
export const TRACES = [
  ...PERSONAL, ...MAKING,
  "copyright", "title", "artist", "album", "music", "lyrics", "cover", "chapters", "caption", "keywords", "rating", "depth", "attachments", "original", "comments", "changes", "notes", "hidden", "editing", "other",
] as const;
export type Trace = (typeof TRACES)[number];

/** Who and where, how it was made, and what somebody may miss. */
export const TRACE_GROUPS = ["personal", "making", "content"] as const;
export type TraceGroup = (typeof TRACE_GROUPS)[number];

/** What nobody misses, whatever file it is taken out of. */
export const SPARE = { personal: PERSONAL, making: MAKING } satisfies Partial<Record<TraceGroup, readonly Trace[]>>;

export interface Told {
  trace: Trace;
  group: TraceGroup;
  /** For a person to read; may be empty. */
  value: string;
}

/** What one or several files tell: what it says when it is one file, and how many files tell it. */
export interface Line extends Told {
  files: number;
  isOut: boolean;
}

/** Of a file: all that it tells, or that nobody could read it, or null until it was asked. */
export type Known = Told[] | "unread" | null;
export const toldBy = ({ told }: Pick<Row, "told">): Told[] => (Array.isArray(told) ? told : []);

/** In the order of the converter. What only some of the chosen files go without is not yet marked. */
export function lines(rows: Row[]): Line[] {
  return TRACES.flatMap((trace) => {
    const own = rows.flatMap((row) => toldBy(row).filter((told) => told.trace === trace).map((told) => ({ told, row })));
    if (own.length === 0) return [];
    const { group, value } = own[0]!.told;
    return [{ trace, group, value: rows.length === 1 ? value : "", files: own.length, isOut: own.every(({ row }) => row.untold.includes(trace)) }];
  });
}

/** What of it a person would least expect in the file. */
const UNEXPECTED: Trace[] = ["place", "aiLabel", "comments", "changes", "hidden", "notes", "faces"];
export const unexpected = (told: Told[]): Trace | undefined => UNEXPECTED.find((trace) => told.some((one) => one.trace === trace));

const BY_AN_AI: Trace[] = ["aiLabel", "prompt", "generation"];
/** An AI may have woven a mark into the picture itself, which nothing here takes out. */
export const mayBeMarked = (told: Pick<Told, "trace">[]): boolean => told.some(({ trace }) => BY_AN_AI.includes(trace));

const MOMENT = /^(?:D:)?(\d{4})[:.-]?(\d\d)[:.-]?(\d\d)(?:[ T]?(\d\d):?(\d\d))?/;

/** A date as it stands in a file, the way people write it here; anything else as it is. */
export function dated(value: string, language: string): string {
  const [, year, month, day, hour, minute] = MOMENT.exec(value) ?? [];
  if (!year) return value;
  const when = new Date(Number(year), Number(month) - 1, Number(day), Number(hour ?? 0), Number(minute ?? 0));
  if (when.getMonth() !== Number(month) - 1 || when.getDate() !== Number(day)) return value;
  return when.toLocaleString(language, hour ? { dateStyle: "medium", timeStyle: "short" } : { dateStyle: "medium" });
}
