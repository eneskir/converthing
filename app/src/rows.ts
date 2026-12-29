import type { Also, Asked, Care, CodeSort, FileInfo, FormRules, Look, Loss, Measures, News, Reason, Touch, What, Why } from "./bridge.ts";
import { type Cut, sizeOf } from "./cut.ts";
import { forgotten, isShut, type Password, passwordAfter } from "./locked.ts";
import { asked as askedStills, BEST_ONE, type Stills } from "./stills.ts";
import { ALL_OF_IT, askedPart, isAll, length, type Stretch } from "./stretch.ts";
import { AS_READ, type Reading } from "./scan.ts";
import { subtitleOf } from "./titles.ts";
import { type Known, toldBy, type Trace } from "./traces.ts";

export type State =
  | { is: "waiting" }
  | { is: "working"; done: number }
  | { is: "done"; output: string; also: Also | null; recovery: Also | null; canCompare: boolean; bytes: number; layers: number; losses: Loss[] }
  | { is: "failed"; why: Why };

export interface Row {
  id: number;
  file: FileInfo;
  measures: Measures | null;
  picture: string | null;
  /** Whether the picture is large enough to be shown alone. */
  isLarge?: boolean;
  /** The ending somebody chose, or null for the one it has. */
  to: string | null;
  under: number | null;
  /** Null when the picture stays whole and as large as it is. */
  cut: Cut | null;
  /** Layers that somebody wants out of the result. */
  without: string[];
  /** How it is drawn, when it is a sound that becomes a picture. */
  looks: Look[];
  /** Which pictures are made, when it is a video that becomes one. */
  stills: Stills;
  /** What is seen while it plays, when it is a sound that becomes a video; null: what the converter shows without it. */
  still: string | null;
  password: Password;
  /** The file of subtitles that goes into it. */
  subtitle?: string | null;
  /** What it tells beside what it shows. */
  told: Known;
  /** What of that the result shall not tell. */
  untold: Trace[];
  /** Whether marked changes among them are refused instead of accepted. */
  refusesChanges: boolean;
  /** The part of a sound or a video that is kept. */
  stretch: Stretch;
  /** Whether a small file goes beside the result that gives the original back. */
  recovery: boolean;
  /** The code that a text becomes. */
  code: CodeSort | null;
  /** Who reads a document out; null: a voice for its language. */
  voice: string | null;
  /** The only sound track that is wanted, counted from 0; null: the first one for a sound, all for a video. */
  sound: number | null;
  /** How many colours a picture keeps that is drawn over with lines; null: as many as it has. */
  colours: number | null;
  /** What is done to a picture before it becomes another file. */
  touch: Touch;
  /** How carefully what is said is written down; null: accurately, or not at all if a video has subtitles. */
  care: Care | null;
  /** What is wished for its pages when they are read as pictures. */
  reading: Reading;
  /** Whether the rules of a form are being read for it. */
  isRead?: boolean;
  state: State;
}

export interface Desk {
  rows: Row[];
  nextId: number;
  /** The row whose own choices are shown; those of a single one always are. */
  open: number | null;
  allUnder: number | null;
  folder: string | null;
  /** The rows that are being converted, in the order the converter was told. */
  underWay: number[] | null;
  /** What was in the list before somebody emptied it, until other files come. */
  before: Pick<Desk, "rows" | "allUnder"> | null;
  /** Somebody asked from outside to see what the files tell, and has not seen it yet. */
  wantsTraces: boolean;
}

export const EMPTY: Desk = { rows: [], nextId: 1, open: null, allUnder: null, folder: null, underWay: null, before: null, wantsTraces: false };

/** What is seen of a file: its measures and the address of a small picture. */
export type Sight = Pick<Row, "picture" | "isLarge"> & { measures?: Measures };

export type Act =
  | { do: "add"; files: FileInfo[]; wantsTraces?: boolean }
  | { do: "sawTraces" }
  | { do: "remove"; id: number }
  | { do: "clear" }
  /** What the files are now, by the paths they had. */
  | { do: "renamed"; files: Map<string, FileInfo> }
  | { do: "bringBack" }
  | { do: "looked"; looks: Map<number, Sight> }
  /** Null leaves them as they are. */
  | { do: "end"; ids: number[]; to: string | null }
  /** It becomes a better one of its own kind. */
  | { do: "mend"; id: number }
  | { do: "limit"; id: number; under: number | null }
  | { do: "cut"; id: number; cut: Cut | null }
  /** What a form asks for, read from its rules. */
  | { do: "form"; id: number; form: FormRules; rules: string }
  | { do: "reading"; id: number; isRead: boolean }
  | { do: "without"; id: number; layers: string[] }
  | { do: "looks"; id: number; looks: Look[] }
  | { do: "stills"; id: number; stills: Stills }
  | { do: "still"; id: number; still: string | null }
  | { do: "password"; id: number; password: string }
  | { do: "open"; id: number | null }
  | { do: "subtitle"; id: number; file: string | null }
  | { do: "told"; id: number; told: Known }
  /** Takes these out of the results, or leaves them in. */
  | { do: "untold"; ids: number[]; traces: Trace[]; isOut: boolean }
  | { do: "refuse"; ids: number[]; refuses: boolean }
  | { do: "stretch"; id: number; stretch: Stretch }
  | { do: "recovery"; id: number; isWanted: boolean }
  | { do: "code"; id: number; code: CodeSort | null }
  | { do: "voice"; id: number; voice: string | null }
  | { do: "sound"; id: number; sound: number | null }
  | { do: "colours"; id: number; colours: number | null }
  | { do: "touch"; id: number; touch: Touch }
  | { do: "care"; id: number; care: Care | null }
  | { do: "read"; id: number; reading: Reading }
  | { do: "limitAll"; under: number | null }
  | { do: "saveIn"; folder: string | null }
  | { do: "begin"; ids: number[] }
  | { do: "news"; news: News }
  /** `ends`: how each of them ended; what is told on the way may come later than this. */
  | { do: "over"; ends: News[] };

export const large = (desk: Desk): Row | undefined => (desk.rows.length === 1 ? desk.rows[0] : desk.rows.find((row) => row.id === desk.open));

/** Whether anything can be made of it. */
export const canBecome = ({ file: { what } }: Row) => what !== null && what.offers.length + what.fits.length > 0;

/** Whether it has another ending than its own, and gets that one in a copy. */
export const canBeMended = (what: What) => what.offers.includes(what.ending);

/** Whether it becomes a better one of its own kind. */
export const isRepaired = ({ file: { what }, to }: Row) => what?.mends === true && to === what.ending;

/** Whether its pages can go into a PDF with others. */
export const canBeBound = ({ file: { what } }: Pick<Row, "file">) => what?.hasPages === true;

/** Whether it can go into a video with other pictures. */
export const canBeShown = (row: Pick<Row, "file">) => row.file.what?.family === "picture" && canBeBound(row);

export const canBeFitted = (what: What) => what.fits.length > 0 || what.usualWhenSmall !== null;

const UNTOUCHED: Touch = { noGround: false, times: 1 };
/** Whether its background goes, or it is enlarged. */
export const isTouched = ({ touch }: Row) => touch.noGround || touch.times > 1;
/** Pictures in which one can see through. */
const CLEAR = ["png", "webp", "tif", "avif", "jxl", "gif", "ico", "psd", "pdf"];

/** What it becomes with another touch: a kind that can hold that, but only while it is wanted. */
function endingFor(row: Row, touch: Touch, desk: Desk): string | null {
  const { what } = row.file;
  const now = result(row, desk) ?? what!.ending;
  if (touch.noGround && !row.touch.noGround && !CLEAR.includes(now)) return "png";
  if (!touch.noGround && row.touch.noGround && row.to === "png") return chosen(row, what!.suggested ?? what!.ending);
  return touch.times > 1 && row.to === null && !what!.sizes.includes(what!.ending) ? "png" : row.to;
}

/** Whether a limit counts for this row, its own or the shared one. */
export const isLimited = (row: Row, desk: Desk) => row.file.what !== null && canBeFitted(row.file.what) && (row.under ?? desk.allUnder) !== null;

/** The ending the result will have, or null when nothing would change. */
export function result(row: Row, desk: Desk): string | null {
  const { what } = row.file;
  if (!what) return null;
  if (!isLimited(row, desk)) return row.to ?? (subtitleOf(row, desk) || (row.cut && what.sizes.includes(what.ending)) || isTouched(row) || row.untold.length > 0 || (!isAll(row.stretch) && what.parts?.includes(what.ending)) ? what.ending : null);
  const wanted = row.to ?? what.ending;
  return what.fits.includes(wanted) ? wanted : what.usualWhenSmall;
}

const SOUNDS = new Set(["mp3", "m4a", "aac", "wav", "aiff", "flac", "ogg"]);
export const isSound = (ending: string) => SOUNDS.has(ending);

const DRAWN = new Set(["png", "jpg", "webp"]);
/** Whether a sound becomes one, rather than another sound or a video. */
export const isPicture = (ending: string) => DRAWN.has(ending);
/** Whether it is a sound that becomes a picture. */
export const isDrawn = (row: Row, desk: Desk) => row.file.what?.family === "sound" && DRAWN.has(result(row, desk) ?? "");

/** What it becomes when a phone or a till is to read it. A link can be nothing else. */
export const codeOf = (row: Row): CodeSort | null => (row.file.what?.ending === "url" ? "qr" : row.code);
const CODES = ["svg", "png", "pdf"];

/** Whether it is a document that is read out. */
export const isSpoken = (row: Row, desk: Desk) => row.file.what?.family === "document" && isSound(result(row, desk) ?? "");

/** Endings of documents that are divided into pages, and of those that are not. */
const [IN_PAGES, IN_ONE] = [["docx", "odt", "rtf"], ["html", "epub", "md"]];
/** Whether it is a PDF whose words become a document. */
export const becomesDocument = (row: Row, desk: Desk) => row.file.what?.ending === "pdf" && [...IN_PAGES, ...IN_ONE].includes(result(row, desk) ?? "");
/** Whether that document can have the lines of the scan. */
export const hasPages = (row: Row, desk: Desk) => becomesDocument(row, desk) && IN_PAGES.includes(result(row, desk)!);

/** Whether it becomes something that what is said in it can be written into. */
export const canBeHeard = (row: Row, desk: Desk) => row.file.what?.hears?.includes(result(row, desk) ?? "") === true;
/** Whether what is said in it is written down. A video that has subtitles gives those, unless somebody chose otherwise. */
export const isHeard = (row: Row, desk: Desk) => canBeHeard(row, desk) && (row.care !== null || row.measures?.hasSubtitles === false);

/** Whether it has several sound tracks and one of them can be chosen. */
export function canPickSound(row: Row, desk: Desk): boolean {
  const to = result(row, desk);
  if (to === null || (row.measures?.sounds?.length ?? 0) < 2 || subtitleOf(row, desk) || isOfFrames(row, desk) || to === "gif") return false;
  return isSound(to) || isHeard(row, desk) || row.file.what?.family === "video" && !canBeHeard(row, desk) && (to !== row.file.what.ending || isLimited(row, desk) || !isAll(row.stretch));
}

/** Whether it is a picture that is drawn over with lines, so that the number of its colours can be chosen. */
export const isDrawnOver = (row: Row, desk: Desk) => row.file.what?.draws?.includes(result(row, desk) ?? "") === true;

/** Whether its background can go and it can be enlarged on the way to what it becomes. */
export const canBeTouched = (row: Row, desk: Desk) => row.password === null && row.file.what?.touches?.includes(result(row, desk) ?? row.file.what.ending) === true;

/** Whether it is a video that becomes pictures. */
export const isOfFrames = (row: Row, desk: Desk) => row.file.what?.stills?.includes(result(row, desk) ?? "") === true;
/** Whether what it becomes can go on moving. */
export const canMove = (row: Row, desk: Desk) => row.file.what?.moves?.includes(result(row, desk) ?? "") === true;
export const isMoving = (row: Row, desk: Desk) => isOfFrames(row, desk) && canMove(row, desk) && row.stills.way === "moving";
/** Whether it is a video that becomes a picture and stands still. */
export const isStill = (row: Row, desk: Desk) => isOfFrames(row, desk) && !isMoving(row, desk);

/** Whether it can be cut and get another size as what it becomes. A sheet of many pictures stays whole, and so does one that moves. */
export const canBeCut = (row: Row, desk: Desk) => row.file.what?.sizes.includes(result(row, desk) ?? row.file.what.ending) === true && !(isOfFrames(row, desk) && (row.stills.way === "sheet" || isMoving(row, desk)));
const FILMS = new Set(["mp4", "mov", "mkv", "webm", "avi"]);
/** Whether it is a sound that becomes a video, with a picture that stands still. */
export const isStanding = (row: Row, desk: Desk) => row.file.what?.family === "sound" && FILMS.has(result(row, desk) ?? "");

/** Whether only a part of it can be kept, as what it becomes. */
export const canBeShortened = (row: Row, desk: Desk) => row.password === null && (row.measures?.seconds ?? 0) > 0 && (isHeard(row, desk) || row.file.what?.parts?.includes(result(row, desk) ?? row.file.what.ending) === true) && (!isStill(row, desk) || row.stills.way === "several");

/** Whether it tells more than it shows, and somebody can take that out. */
export const canTell = ({ file: { what }, password }: Row) => password === null && what?.cleans?.includes(what.ending) === true;
/** Whether what it tells can be taken out of what it becomes. */
export const canBeCleaned = (row: Row, desk: Desk) => row.file.what?.cleans?.includes(result(row, desk) ?? row.file.what.ending) === true;

/** Whether a small file could give the original back: only when nothing but the kind changes. */
export const canComeBack = (row: Row, desk: Desk) => row.file.what?.recovers?.includes(result(row, desk) ?? "") === true && !isLimited(row, desk) && row.untold.length === 0 && !isTouched(row) && isAll(row.stretch) && !(row.cut && canBeCut(row, desk)) && !subtitleOf(row, desk);

/** What somebody writes in. */
const EDITED = "docx";

/** The endings to choose from: the one it has first, the others as the converter orders them. */
export function endings(row: Row, desk: Desk): string[] {
  const { what } = row.file;
  if (!what) return [];
  if (row.code) return CODES;
  const offers = (isLimited(row, desk) ? what.fits : what.offers).filter((ending) => ending !== what.ending);
  // Whoever has a scan mostly wants to write in it.
  const possible = row.measures?.isScanned && offers.includes(EDITED) ? [EDITED, ...offers.filter((ending) => ending !== EDITED && ending !== "cdr"), ...offers.filter((ending) => ending === "cdr")] : offers;
  // A link is not offered as itself: its choices are those of its QR code.
  return what.ending === "url" || (isLimited(row, desk) && !what.fits.includes(what.ending)) ? possible : [what.ending, ...possible];
}

/** The other files that are still to be converted and can become the same as this one. */
export function alike(row: Row, desk: Desk): number[] {
  const choice = endings(row, desk).join();
  return desk.rows
    .filter((other) => other !== row && (other.state.is === "waiting" || other.state.is === "failed"))
    .filter((other) => other.file.what?.ending === row.file.what?.ending && endings(other, desk).join() === choice)
    .map((other) => other.id);
}

/** What lies in the file itself: trying it again would end the same way. */
const HOPELESS: Reason[] = ["damaged", "locked", "restricted", "unsureRar", "lockedDocument", "notByOffice", "signed", "noDrawing", "noShapes", "onlyIllustrator", "onlyForPrint", "noPicture", "notYet", "broken", "noColour", "noFiles", "noPictures", "noPlaces", "noEntries", "noLink", "notCleaned", "editingStays", "noPart", "notSoLong", "noSpeech", "noSubject"];
export const isHopeless = ({ state }: Pick<Row, "state">): boolean => state.is === "failed" && HOPELESS.includes(state.why.word);

export const FAMILIES = ["picture", "video", "sound", "design", "document", "archive"] as const;

/** Files of one family that are still to be converted, for one choice together. */
export interface Group {
  family: (typeof FAMILIES)[number];
  rows: Row[];
  /** What at least one of them can become. */
  endings: string[];
  /** What all of them will be; null when all stay as they are, undefined when they differ. */
  chosen: string | null | undefined;
  /** The ones that can become this. */
  fits: (ending: string | null) => number[];
}

export function groups(desk: Desk): Group[] {
  const open = desk.rows.filter((row) => row.state.is !== "done" && !isHopeless(row) && endings(row, desk).length > 1);
  return FAMILIES.flatMap((family) => {
    const rows = open.filter((row) => row.file.what!.family === family);
    if (rows.length === 0) return [];
    const possible = new Map(rows.map((row) => [row.id, endings(row, desk)]));
    const own = (row: Row) => row.file.what!.ending;
    const later = new Set(rows.map((row) => result(row, desk) ?? own(row)));
    const areLeft = rows.every((row) => !willChange(row, desk));
    const all = new Set(rows.flatMap((row) => possible.get(row.id)!.filter((ending) => ending !== own(row) || canBeMended(row.file.what!))));
    return [{
      family, rows, chosen: areLeft ? null : later.size === 1 ? [...later][0] : undefined,
      endings: [...all],
      fits: (ending) => rows.filter((row) => ending === null || possible.get(row.id)!.includes(ending)).map((row) => row.id),
    }];
  });
}

/** What there is to convert. */
export const ready = (desk: Desk): Row[] =>
  desk.rows.filter((row) => (row.state.is === "waiting" || row.state.is === "failed") && !isHopeless(row) && !isShut(row)).filter((row) => result(row, desk) !== null && (!isDrawn(row, desk) || row.looks.length > 0));

/** Whether it waits for somebody to type its password. */
export const lacksPassword = (row: Row, desk: Desk) => row.password === "" && row.state.is === "waiting" && result(row, desk) !== null;

/** The ending on its name, when that says something else than what is inside. */
export const wrongEnding = ({ file, state }: Row): string | null => (file.what && !file.what.isNamedRight && file.ending !== "" && state.is !== "done" ? file.ending : null);

/** Whether its ending is still to become another one. */
export function willChange(row: Row, desk: Desk): boolean {
  const to = result(row, desk);
  const { what } = row.file;
  return to !== null && what !== null && (to !== what.ending || !what.isNamedRight) && row.state.is !== "done" && !isHopeless(row);
}

/** `called`: what each way to draw a sound is called. */
export function asked(rows: Row[], desk: Desk, called: Record<Look, string>): Asked {
  const looks = (row: Row) => (isDrawn(row, desk) ? row.looks.map((look) => ({ look, name: row.looks.length > 1 ? called[look] : "" })) : []);
  const cut = (row: Row) => (row.cut && canBeCut(row, desk) ? { area: row.cut.area, size: sizeOf(row.cut, canBeTouched(row, desk) ? row.touch.times : 1), rules: row.cut.rules } : null);
  const titles = (row: Row) => { const file = subtitleOf(row, desk); return file ? { subtitles: [file] } : {}; };
  const further = (row: Row) => ({
    ...(row.untold.length > 0 && { untold: row.untold }),
    ...(row.refusesChanges && row.untold.includes("changes") && { refusesChanges: true }),
    ...(!isAll(row.stretch) && canBeShortened(row, desk) && { part: askedPart(row.stretch) }),
    ...(row.recovery && canComeBack(row, desk) && { recovery: true }),
    ...(row.code && { code: row.code }),
    ...(row.voice && isSpoken(row, desk) && { voice: row.voice }),
    ...(row.sound !== null && canPickSound(row, desk) && { sound: row.sound }),
    ...(row.colours && isDrawnOver(row, desk) && { colours: row.colours }),
    ...(isTouched(row) && canBeTouched(row, desk) && { touch: row.touch }),
    ...(isHeard(row, desk) && { care: row.care ?? "accurate" }),
    ...(becomesDocument(row, desk) && { reading: { ...row.reading, keepsLines: row.reading.keepsLines && hasPages(row, desk) } }),
  });
  const wishes = rows.map((row) => ({ path: row.file.path, to: result(row, desk), under: row.under, cut: cut(row), without: row.without, looks: looks(row), still: isStanding(row, desk) ? row.still : null, ...titles(row), ...(row.password && { password: row.password }), ...(isOfFrames(row, desk) && { stills: askedStills(isStill(row, desk) && row.stills.way === "moving" ? BEST_ONE : row.stills, length(row.stretch, row.measures?.seconds ?? 0)) }), ...further(row) }));
  const now = new Set(rows.map((row) => row.id));
  const others = desk.rows.filter((row) => !now.has(row.id));
  const taken = others.reduce((sum, { file, state }) => sum + (state.is === "done" ? state.bytes : file.bytes), 0);
  return { wishes, allUnder: desk.allUnder, taken, folder: desk.folder };
}

const WAITING: State = { is: "waiting" };

/** The ending somebody chose, or null when it says no more than what the file is already. */
const chosen = ({ file: { what } }: Row, to: string | null) => (what && to === what.ending && !canBeMended(what) ? null : to);
const isSame = (one: Cut | null, other: Cut | null) => JSON.stringify(one) === JSON.stringify(other);

export function act(desk: Desk, action: Act): Desk {
  const changeAll = (ids: Set<number>, with_: (row: Row) => Partial<Row>): Desk => ({
    ...desk,
    rows: desk.rows.map((row) => (ids.has(row.id) ? { ...row, ...with_(row) } : row)),
  });
  const change = (id: number, with_: (row: Row) => Partial<Row>) => changeAll(new Set([id]), with_);
  switch (action.do) {
    case "add": {
      const known = new Set(desk.rows.map((row) => row.file.path));
      const fresh = action.files.filter((file) => !known.has(file.path) && known.add(file.path));
      const rows = fresh.map((file, place): Row => ({
        id: desk.nextId + place, file, measures: null, picture: null, to: file.what?.suggested ?? null, under: null, cut: null, without: [], looks: ["map"], stills: BEST_ONE, still: null, password: file.what?.isLocked ? "" : null, told: null, untold: [], refusesChanges: false, stretch: ALL_OF_IT, recovery: false, code: null, voice: null, sound: null, colours: null, touch: UNTOUCHED, care: null, reading: AS_READ, state: WAITING,
      }));
      return { ...desk, rows: [...desk.rows, ...rows], nextId: desk.nextId + rows.length, open: rows.length > 0 ? null : desk.open, before: rows.length > 0 ? null : desk.before, wantsTraces: action.wantsTraces ?? false };
    }
    case "sawTraces":
      return { ...desk, wantsTraces: false };
    case "remove": {
      const rows = desk.rows.filter((row) => row.id !== action.id || row.state.is === "working");
      return { ...desk, rows, allUnder: rows.length > 0 ? desk.allUnder : null };
    }
    case "renamed":
      return { ...desk, rows: desk.rows.map((row) => { const file = action.files.get(row.file.path); return file ? { ...row, file } : row; }) };
    case "clear":
      return { ...desk, rows: [], allUnder: null, before: { rows: desk.rows.map(forgotten), allUnder: desk.allUnder } };
    case "bringBack":
      return { ...desk, ...desk.before, before: null };
    case "looked":
      return { ...desk, rows: desk.rows.map((row) => (action.looks.has(row.id) ? { ...row, ...action.looks.get(row.id) } : row)) };
    case "end":
      return changeAll(new Set(action.ids), (row) => ({ to: chosen(row, action.to), without: [], ...(action.to === null && { code: null }), state: WAITING }));
    case "mend":
      return change(action.id, (row) => ({ to: row.file.what!.ending, state: WAITING }));
    case "limit":
      return { ...change(action.id, () => ({ under: action.under, state: WAITING })), allUnder: desk.rows.length > 1 ? desk.allUnder : null };
    case "form":
      // The rules are read in a file, and by then its conversion may have begun.
      return change(action.id, (row) => (row.state.is === "working" ? {} : {
        cut: { area: action.form.area, size: action.form.size, isTold: true, rules: action.rules }, under: action.form.under, to: action.form.ending ? chosen(row, action.form.ending) : row.to, state: WAITING,
      }));
    case "reading":
      return change(action.id, () => ({ isRead: action.isRead }));
    case "cut":
      return change(action.id, (row) => (isSame(row.cut, action.cut) ? {} : { cut: action.cut, state: WAITING }));
    case "without":
      return change(action.id, () => ({ without: action.layers, state: WAITING }));
    case "looks":
      return change(action.id, () => ({ looks: action.looks, state: WAITING }));
    case "stills":
      return change(action.id, () => ({ stills: action.stills, state: WAITING }));
    case "still":
      return change(action.id, () => ({ still: action.still, state: WAITING }));
    case "password":
      return change(action.id, () => ({ password: action.password, state: WAITING }));
    case "subtitle":
      return change(action.id, () => ({ subtitle: action.file, state: WAITING }));
    case "told":
      return change(action.id, () => ({ told: action.told }));
    case "refuse":
      return changeAll(new Set(action.ids), (row) => (row.state.is === "working" ? {} : { refusesChanges: action.refuses, state: WAITING }));
    case "untold":
      return changeAll(new Set(action.ids), (row) => {
        const own = toldBy(row).map(({ trace }) => trace).filter((trace) => action.traces.includes(trace));
        if (own.length === 0 || row.state.is === "working") return {};
        const others = row.untold.filter((trace) => !own.includes(trace));
        return { untold: action.isOut ? [...others, ...own] : others, state: WAITING };
      });
    case "stretch":
      return change(action.id, (row) => (row.stretch.from === action.stretch.from && row.stretch.to === action.stretch.to ? {} : { stretch: action.stretch, state: WAITING }));
    case "recovery":
      return change(action.id, () => ({ recovery: action.isWanted, state: WAITING }));
    case "code":
      return change(action.id, () => ({ code: action.code, to: action.code && CODES[0]!, state: WAITING }));
    case "voice":
      return change(action.id, () => ({ voice: action.voice, state: WAITING }));
    case "sound":
      return change(action.id, () => ({ sound: action.sound, state: WAITING }));
    case "colours":
      return change(action.id, () => ({ colours: action.colours, state: WAITING }));
    case "touch":
      return change(action.id, (row) => ({ touch: action.touch, to: endingFor(row, action.touch, desk), state: WAITING }));
    case "read":
      return change(action.id, () => ({ reading: action.reading, state: WAITING }));
    case "care":
      return change(action.id, () => ({ care: action.care, state: WAITING }));
    case "open":
      return { ...desk, open: action.id };
    case "limitAll":
      return { ...desk, allUnder: action.under, rows: desk.rows.map((row) => ({ ...row, under: null, state: WAITING })) };
    case "saveIn":
      return { ...desk, folder: action.folder };
    case "begin": {
      const begun = new Set(action.ids);
      const rows = desk.rows.map((row) => (begun.has(row.id) ? { ...row, state: { is: "working", done: 0 } as State } : row));
      return { ...desk, underWay: action.ids, rows };
    }
    case "news": {
      const { news } = action;
      const id = desk.underWay?.[news.place];
      return id === undefined ? desk : change(id, (row) => ({ state: after(news), password: passwordAfter(row.password, news) }));
    }
    case "over": {
      const ends = new Map(action.ends.map((news) => [desk.underWay?.[news.place], news]));
      return { ...desk, underWay: null, rows: desk.rows.map((row) => {
        const news = ends.get(row.id);
        return row.state.is === "working" ? { ...row, state: news ? after(news) : WAITING, password: passwordAfter(row.password, news) } : row;
      }) };
    }
  }
}

/** The files that came of it. */
export const results = ({ state }: Row): string[] => (state.is === "done" ? [state.output, ...(state.also ? [state.also.output] : []), ...(state.recovery ? [state.recovery.output] : [])] : []);

export function after(news: News): State {
  switch (news.is) {
    case "working":
      return { is: "working", done: news.done };
    case "done":
      return { is: "done", output: news.output, also: news.also, recovery: news.recovery ?? null, canCompare: news.canCompare ?? false, bytes: news.bytes, layers: news.layers, losses: news.losses };
    case "failed":
      return { is: "failed", why: news.why };
    case "stopped":
      return WAITING;
  }
}
