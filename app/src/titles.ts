/** Which files of subtitles can go into a video, and in which order they are offered. */
import { type Desk, isLimited, type Row } from "./rows.ts";

const SUBTITLES = new Set(["srt", "vtt", "ass", "ssa", "sub", "sbv"]);
/** The kinds of video that hold tracks of text. */
const HOLDING = new Set(["mp4", "mov", "mkv", "webm"]);

export const isSubtitle = ({ file: { what } }: Row) => what !== null && SUBTITLES.has(what.ending);

export function canTake(row: Row, desk: Desk): boolean {
  const { what } = row.file;
  if (what?.family !== "video") return false;
  const wanted = row.to ?? what.ending;
  return HOLDING.has((isLimited(row, desk) && !what.fits.includes(wanted) ? what.usualWhenSmall : wanted) ?? "");
}

/** The subtitles that go into it. */
export const subtitleOf = (row: Row, desk: Desk): string | null => (row.subtitle && canTake(row, desk) ? row.subtitle : null);

const nameOf = (path: string) => path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf(String.fromCharCode(92))) + 1);
const stem = (name: string) => name.replace(/\.[^.]*$/, "").toLowerCase();

/** Those with the name of the video first, whole before with a language behind it. */
export function offered(video: string, beside: string[], rows: Row[], chosen: string | null): { path: string; told: string }[] {
  const own = stem(nameOf(video));
  const rank = (path: string) => {
    const name = stem(nameOf(path));
    return name === own ? 0 : name.startsWith(`${own}.`) ? 1 : 2;
  };
  const listed = rows.filter(isSubtitle).map((row) => row.file.path);
  const paths = [...new Set([...beside, ...listed, ...(chosen ? [chosen] : [])])];
  paths.sort((one, other) => rank(one) - rank(other) || nameOf(one).localeCompare(nameOf(other)));
  const names = paths.map(nameOf);
  // Two of one name are told apart by their folders.
  return paths.map((path) => ({ path, told: names.indexOf(nameOf(path)) === names.lastIndexOf(nameOf(path)) ? nameOf(path) : path }));
}
