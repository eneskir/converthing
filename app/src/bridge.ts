import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";

import type { FolderRule, Folders, Format } from "./folders.ts";
import type { Mark, Place } from "./hiding.ts";
import type { Found, Rename } from "./naming.ts";
import type { Area } from "./crop.ts";
import type { Reading, Seen } from "./scan.ts";
import type { AskedStills } from "./stills.ts";
import { stills, type StillsBridge } from "./stillsBridge.ts";
import type { Told, Trace } from "./traces.ts";
import type { Language } from "./words.ts";

export interface What {
  ending: string;
  family: "picture" | "sound" | "video" | "document" | "design" | "archive" | "program";
  isNamedRight: boolean;
  offers: string[];
  fits: string[];
  usualWhenSmall: string | null;
  suggested: string | null;
  /** The endings in which it can have another size. */
  sizes: string[];
  /** The endings of pictures in which a video stands still. */
  stills?: string[];
  /** Those of them that can go on moving. */
  moves?: string[];
  /** Whether a better one of its own kind can be made: subtitles whose letters or times are wrong. */
  mends?: boolean;
  /** The codes that a short text fits into. */
  codes?: CodeSort[];
  /** The endings for which a picture is drawn over with lines. */
  draws?: string[];
  /** The endings it can have when its background goes or it is enlarged; none without the part that does that. */
  touches?: string[];
  /** The endings that what is said in it can have. */
  hears?: string[];
  /** The program of Office that some of its endings need and this computer does not have, and those. */
  lacking?: [string, string[]] | null;
  /** The endings that a part of a sound or a video can have. */
  parts?: string[];
  /** The endings beside which a small file may give the original back. */
  recovers?: string[];
  /** The endings, its own too, out of which can be taken what it tells beside what it shows. */
  cleans?: string[];
  /** Whether pages of it can go into a PDF. */
  hasPages: boolean;
  /** Whether they can be photos of paper. */
  canBeStraightened: boolean;
  /** Whether it opens only with a password, and does so here. */
  isLocked: boolean;
}

export interface FileInfo {
  path: string;
  name: string;
  ending: string;
  bytes: number;
  /** Null when nobody can tell what the file is. */
  what: What | null;
  /** It lies in the cloud, and reading it would fetch it. */
  isAway?: boolean;
}

export interface Measures {
  size: [number, number] | null;
  seconds: number | null;
  /** The sound tracks. */
  sounds?: Heard[];
  hasSubtitles?: boolean;
  /** Whether it is a PDF whose first page is a picture of one. */
  isScanned?: boolean;
}

/** What a file tells of one of its sound tracks. */
export interface Heard {
  /** Such as `eng`; empty when nobody can tell. */
  language: string;
  /** How its maker called it. */
  title: string;
  channels: number;
}

/** What a form asks of one photo. */
export interface FormRules {
  size: [number, number];
  /** The part of the photo that is kept when nobody chooses another. */
  area: Area;
  under: number | null;
  /** The ending the photo gets, or null when the form does not say. */
  ending: string | null;
}

/** The ways a sound can be drawn: its tones, or how loud it is. */
export const LOOKS = ["map", "wave"] as const;
export type Look = (typeof LOOKS)[number];

export interface Wish {
  path: string;
  to: string | null;
  under: number | null;
  /** The part of a picture that is kept, how large it becomes, and the rules it was made for. */
  cut: { area: Area; size: [number, number]; rules: string | null } | null;
  /** Layers the result goes without. */
  without: string[];
  /** One result for each, its name after that of the file when there are more. Empty for what is not a sound that is drawn. */
  looks: { look: Look; name: string }[];
  /** Which pictures of a video that becomes one. */
  stills?: AskedStills;
  /** The picture that is seen while a sound plays that becomes a video. */
  still: string | null;
  /** What opens a locked file. */
  password?: string;
  /** Files of subtitles that go into a video. */
  subtitles?: string[];
  /** What the result shall not tell. */
  untold?: Trace[];
  /** Whether marked changes among them are refused instead of accepted. */
  refusesChanges?: boolean;
  /** The seconds that are kept; null: to its end. */
  part?: [number, number | null];
  /** Whether a small file goes beside the result that gives the original back with it. */
  recovery?: boolean;
  /** The code that a text becomes. */
  code?: CodeSort;
  /** Who reads a document out. */
  voice?: string;
  /** The only sound track that is wanted, counted from 0. */
  sound?: number;
  /** How many colours a picture keeps that is drawn over with lines. */
  colours?: number;
  touch?: Touch;
  /** How carefully what is said is written down. */
  care?: Care;
  /** What is wished for pages that are read as pictures. */
  reading?: Reading;
}

/** What is done to a picture before it becomes another file. */
export interface Touch {
  /** Only what it shows stays, and one sees through around it. */
  noGround: boolean;
  /** How many times as wide and as high it becomes. */
  times: 1 | 2 | 4;
}

export type Care = "fast" | "accurate" | "veryAccurate";

/** A result to be laid on its original. */
export interface Pair {
  original: string;
  result: string;
  /** The second of the result, and the one of the original where the result begins. */
  at: number;
  begins: number;
  page: number;
  /** The part of the original that became the result. */
  area: Area | null;
  /** The part of the result that is looked at. */
  view: Area | null;
  longest: number;
}

export interface Compared {
  /** Of the result, in dots. */
  size: [number, number];
  /** By how much a dot differs at most, from 0 to 255, and how many of them do. */
  most: number;
  share: number;
  /** Whether the original had to be brought to the size of the result. */
  isScaled: boolean;
  /** How many times stronger than it is the difference is shown. */
  stronger: number;
  /** Addresses of pictures. */
  before: string;
  after: string;
  difference: string;
}

/** What a text can become to be read by a phone or a till. */
export type CodeSort = "qr" | "bars" | "matrix";

export interface AskedHiding {
  path: string;
  places: Place[];
  /** Without its ending. */
  name: string;
  folder: string | null;
}

/** A voice of Windows, and what it speaks, such as `tr-TR`. */
export interface Voice {
  name: string;
  language: string;
}

/** The code of a link or a text: the link, and an address of its picture. */
export interface Code {
  link: string;
  picture: string;
}

export type Reason = "unknown" | "noWay" | "notForAForm" | "nothingLeft" | "formUnmet" | "tooSmall" | "missingPart" | "disk" | "noRoom" | "noMemory" | "nameTaken" | "locked" | "restricted" | "lockedArchive" | "wrongPassword" | "missingArchivePart" | "unsureRar" | "lockedDocument" | "noOffice" | "notByOffice" | "signed" | "noDrawing" | "onlyIllustrator" | "onlyForPrint" | "noPicture" | "noText" | "noTable" | "noReader" | "noVoice" | "notYet" | "broken" | "noSound" | "noSpeech" | "noSubject" | "noVideo" | "noSubtitle" | "noColour" | "noFiles" | "noPictures" | "noPlaces" | "noShapes" | "noEntries" | "noLink" | "notCopied" | "otherOutlines" | "damaged" | "notCleaned" | "editingStays" | "noPart" | "notSoLong" | "noPartner";

export interface Why {
  word: Reason;
  bytes: number | null;
  detail: string;
}

/** Something the result does not have as the original had it. */
export interface Loss {
  /** The layer it is about, or empty. */
  layer: string;
  what: string;
}

/** A second result of the same file. */
export interface Also {
  output: string;
  bytes: number;
}

export type News =
  | { is: "working"; place: number; done: number }
  /** `bytes`: of all results together. */
  | { is: "done"; place: number; output: string; also: Also | null; recovery?: Also | null; canCompare?: boolean; bytes: number; layers: number; losses: Loss[] }
  | { is: "failed"; place: number; why: Why }
  | { is: "stopped"; place: number };

export interface Asked {
  wishes: Wish[];
  allUnder: number | null;
  /** What the files of the list that are not converted now weigh. */
  taken: number;
  folder: string | null;
}

/** Pages for one PDF, in their order. */
export interface AskedBook {
  pages: { file: string; number: number; turns: number; straighten: boolean }[];
  ending: "pdf" | "cbz";
  /** Without its ending. */
  name: string;
  /** Null: next to the first file. */
  folder: string | null;
  under: number | null;
  /** Whether the words in its pictures can be found and copied. */
  searchable: boolean;
}

/** Pictures for one video, in their order. */
export interface AskedSlides {
  /** Null: as long as the others. */
  pictures: { file: string; seconds: number | null }[];
  each: number | null;
  sound: string | null;
  /** Without its ending. */
  name: string;
  /** Null: next to the first file. */
  folder: string | null;
  under: number | null;
}

/** What the program is, and whose work is in it. */
export interface About {
  version: string;
  notices: string | null;
}

/** How a file was renamed, or why it was not. */
export interface Renamed {
  path: string;
  new: string | null;
  why: string | null;
}

export interface Settings {
  /** Whether a file is converted when its ending is changed by hand. */
  watches: boolean;
  folders: { path: string; state: "fine" | "cloud" | "network" | "gone" }[];
  /** Null: as Windows speaks. */
  language: Language | null;
  /** Null: as Windows looks. */
  theme: "light" | "dark" | null;
  /** Where results go when nobody says otherwise; null: next to the originals. */
  saveIn: string | null;
  /** What renamed files are not to tell any more, beside what they show. */
  untold: Trace[];
  /** For how many days the originals of renamed files are kept; null: for ever. */
  keptFor: number | null;
  /** Whether files can be dropped at the edge of the screen. */
  edge: boolean;
  /** How many bytes they take. */
  kept: number;
  keptIn: string;
  /** Whether it starts with Windows; null: it cannot. */
  startup: "on" | "off" | "refused" | null;
}

/** A change that can be undone. */
export interface Past {
  id: string;
  old: string;
  new: string;
  when: number;
  losses: string[];
}

/** A file in a watched folder that got an ending which is none. */
export interface Slip {
  old: string;
  new: string;
  when: number;
  /** The endings it was probably meant to have. */
  meant: string[];
}

export interface CardFailure {
  path: string;
  why: Why;
  /** Whether it may pass when it is tried again. */
  again: boolean;
}

/** What the small window shows. */
export interface CardNews {
  isWorking: boolean;
  all: number;
  done: number;
  /** Of all files together, from 0 to 1. */
  share: number;
  now: string | null;
  /** How many results there are. */
  made: number;
  failed: CardFailure[];
  changed: { path: string; losses: Loss[] }[];
  /** Files that were left alone, because they already weigh no more than was asked. */
  light: { files: string[]; under: number };
  slips: Slip[];
}

export interface CardBridge {
  news(): Promise<CardNews>;
  onNews(tell: () => void): () => void;
  /** Makes the window this high. */
  fit(height: number): Promise<void>;
  stop(): Promise<void>;
  again(): Promise<void>;
  reveal(): Promise<void>;
  /** Opens a file in the large window. */
  open(path: string): Promise<void>;
  close(): Promise<void>;
}

export interface Bridge {
  /** Whether this is the small window. */
  isCard: boolean;
  isEdge: boolean;
  /** What stands at the edge of the screen while files are dragged there. */
  edge: {
    /** What all of them can become. */
    endings(): Promise<string[]>;
    onCome(tell: () => void): () => void;
    /** Null when they are not over it any more. */
    onDrag(tell: (at: { x: number; y: number } | null, isDropped: boolean) => void): () => void;
    /** Null shows them in the list. */
    drop(to: string | null): Promise<void>;
  };
  card: CardBridge;
  stills: StillsBridge;
  files(paths: string[]): Promise<FileInfo[]>;
  measures(path: string): Promise<Measures>;
  /** The measures and, where there is one, the address of a small picture. */
  look(path: string, longest: number): Promise<{ measures: Measures; picture: string | null }>;
  /** An address the page can show, or null. */
  preview(path: string, longest: number): Promise<string | null>;
  /** The picture without its background. */
  cleared(path: string, longest: number): Promise<string>;
  /** An address of the picture that a sound becomes. */
  drawn(path: string, look: Look, longest: number, part: [number, number | null] | null): Promise<string>;
  /** An address of what is seen while a sound plays that becomes a video. */
  standing(path: string, longest: number): Promise<string>;
  /** What a file tells beside what it shows. */
  traces(path: string): Promise<Told[]>;
  /** The original and the result at the same place and in the same size, and their difference. */
  compare(pair: Pair): Promise<Compared>;
  /** How loud a sound is from its beginning to its end, from 0 to 1. */
  loudness(path: string): Promise<number[]>;
  /** Null when the text has no rule a photo can be measured by. */
  form(path: string, text: string, size: [number, number]): Promise<FormRules | null>;
  /** Tells how it goes on, and gives how each file ended. */
  convert(asked: Asked, tell: (news: News) => void): Promise<News[]>;
  /** How many pages a file has; it fails with a `Why`. */
  pages(path: string): Promise<number>;
  /** An address of the picture of one page. */
  leaf(path: string, number: number, longest: number): Promise<string>;
  /** The sheet of paper in a photo, or null when it stays as it is. */
  straightLeaf(path: string, number: number, longest: number): Promise<string | null>;
  /** Makes one PDF of pages. The place of a failure is that of the first page of the file at fault, or none of them. */
  bind(asked: AskedBook, tell: (news: News) => void): Promise<News>;
  /** Makes one video of pictures. The place of a failure is that of the picture at fault, or none of them. */
  show(asked: AskedSlides, tell: (news: News) => void): Promise<News>;
  /** Reads a file and tells what in it looks like it belongs to a person; it fails with a `Why`. */
  findPrivate(path: string, tell: (done: number) => void): Promise<{ pages: number; marks: Mark[] }>;
  /** Reads the pages of a PDF that are pictures, for somebody who looks the words over; it fails with a `Why`. */
  readScan(path: string, language: string | null, tell: (done: number) => void): Promise<Seen>;
  /** Ends the reading of a scan. */
  leaveScan(): Promise<void>;
  /** Where these words stand in the file that was read last. */
  findWords(path: string, words: string): Promise<Mark[]>;
  /** Forgets the file that was read last. */
  leavePrivate(): Promise<void>;
  /** Makes a PDF of pictures of the pages with these places black. */
  hide(asked: AskedHiding, tell: (news: News) => void): Promise<News>;
  /** Looks in each file for a name, and tells it as soon as it is known. */
  names(paths: string[], tell: (found: Found) => void): Promise<void>;
  /** Ends the reading. */
  leaveNames(): Promise<void>;
  rename(files: Rename[]): Promise<Renamed[]>;
  /** What each kind of file can become, whatever is in it. */
  formats(): Promise<Format[]>;
  folders(): Promise<Folders>;
  changeFolders(rules: FolderRule[]): Promise<Folders>;
  /** Converts the files too that were there before the rule. */
  convertThere(id: number): Promise<void>;
  stopThere(): Promise<void>;
  /** Tells when something was converted by a rule. */
  onTended(tell: () => void): () => void;
  stop(): Promise<void>;
  chooseFiles(): Promise<string[]>;
  /** The files of subtitles beside a video. */
  beside(path: string): Promise<string[]>;
  /** The first words of subtitles; null when the file is none. */
  line(path: string): Promise<string | null>;
  code(path: string, sort: CodeSort): Promise<Code>;
  voices(): Promise<Voice[]>;
  /** How carefully speech can be written down here. */
  cares(): Promise<Care[]>;
  chooseFolder(): Promise<string | null>;
  reveal(paths: string[]): Promise<void>;
  settings(): Promise<Settings>;
  changeSettings(settings: Settings): Promise<Settings>;
  about(): Promise<About>;
  history(): Promise<Past[]>;
  undo(id: string): Promise<void>;
  slips(): Promise<Slip[]>;
  /** Gives the file this ending and makes it what that says; without one it gets its old name back. */
  mend(path: string, ending: string | null): Promise<void>;
  /** The name was meant so. */
  leave(path: string): Promise<void>;
  /** Tells when a file was changed by its new name, or changed back, or got a wrong one. */
  onChanged(tell: () => void): () => void;
  onDrop(over: (is: boolean) => void, drop: (paths: string[]) => void): () => void;
  /** Gives the files that somebody handed to the program from outside, now and whenever there are more. */
  onGiven(take: (paths: string[], wantsTraces: boolean) => void): () => void;
  minimize(): void;
  maximize(): void;
  /** Tells whether the window fills the screen, now and whenever that changes. */
  onMaximized(tell: (is: boolean) => void): () => void;
  close(): void;
}

const addressOf = (picture: BlobPart) => URL.createObjectURL(new Blob([picture], { type: "image/webp" }));

const onEvent = (name: string, tell: () => void) => {
  const listening = listen(name, tell);
  return () => void listening.then((end) => end());
};

const tauri: Bridge = {
  stills,
  get isCard() { return getCurrentWindow().label === "card"; },
  get isEdge() { return getCurrentWindow().label === "edge"; },
  edge: {
    endings: () => invoke("edge_endings"),
    onCome(tell) {
      const listening = listen("edge", tell);
      void listening.then(tell);
      return () => void listening.then((end) => end());
    },
    onDrag(tell) {
      const listening = getCurrentWebview().onDragDropEvent(({ payload }) => {
        const at = payload.type === "leave" ? null : payload.position;
        tell(at && { x: at.x / devicePixelRatio, y: at.y / devicePixelRatio }, payload.type === "drop");
      });
      return () => void listening.then((end) => end());
    },
    drop: (to) => invoke("drop_at_edge", { to }),
  },
  card: {
    news: () => invoke("card"),
    onNews: (tell) => onEvent("card", tell),
    fit: (height) => invoke("fit_card", { height }),
    stop: () => invoke("stop_card"),
    again: () => invoke("try_card_again"),
    reveal: () => invoke("reveal_card"),
    open: (path) => invoke("open_from_card", { path }),
    close: () => invoke("close_card"),
  },
  files: (paths) => invoke("files", { paths }),
  measures: (path) => invoke("measures", { path }),
  async look(path, longest) {
    const { measures, picture } = await invoke<{ measures: Measures; picture: number[] | null }>("look", { path, longest });
    return { measures, picture: picture && addressOf(new Uint8Array(picture)) };
  },
  async preview(path, longest) {
    const picture = await invoke<ArrayBuffer>("preview", { path, longest });
    return picture.byteLength > 0 ? addressOf(picture) : null;
  },
  drawn: async (path, look, longest, part) => addressOf(await invoke<ArrayBuffer>("drawn", { path, look, longest, part })),
  cleared: async (path, longest) => addressOf(await invoke<ArrayBuffer>("cleared", { path, longest })),
  standing: async (path, longest) => addressOf(await invoke<ArrayBuffer>("standing", { path, longest })),
  traces: (path) => invoke("traces", { path }),
  async compare(pair) {
    const bytes = await invoke<ArrayBuffer>("compare", { pair });
    const long = new DataView(bytes).getUint32(0, true);
    const { lengths, ...facts } = JSON.parse(new TextDecoder().decode(new Uint8Array(bytes, 4, long))) as Omit<Compared, "before" | "after" | "difference"> & { lengths: [number, number, number] };
    let from = 4 + long;
    const [before, after, difference] = lengths.map((length) => addressOf(bytes.slice(from, (from += length)))) as [string, string, string];
    return { ...facts, before, after, difference };
  },
  loudness: (path) => invoke("loudness", { path }),
  form: (path, text, size) => invoke("form", { path, text, size }),
  convert(asked, tell) {
    const news = new Channel<News>();
    news.onmessage = tell;
    return invoke("convert", { asked, news });
  },
  pages: (path) => invoke("pages", { path }),
  leaf: async (path, number, longest) => addressOf(await invoke<ArrayBuffer>("leaf", { path, number, longest })),
  async straightLeaf(path, number, longest) {
    const bytes = await invoke<ArrayBuffer>("straight_leaf", { path, number, longest });
    return bytes.byteLength > 0 ? addressOf(bytes) : null;
  },
  bind(asked, tell) {
    const news = new Channel<News>();
    news.onmessage = tell;
    return invoke("bind_pages", { asked, news });
  },
  show(asked, tell) {
    const news = new Channel<News>();
    news.onmessage = tell;
    return invoke("show_pictures", { asked, news });
  },
  readScan(path, language, tell) {
    const news = new Channel<number>();
    news.onmessage = tell;
    return invoke("read_scan", { path, language, news });
  },
  leaveScan: () => invoke("leave_scan"),
  findPrivate(path, tell) {
    const news = new Channel<number>();
    news.onmessage = tell;
    return invoke("find_private", { path, news });
  },
  findWords: (path, words) => invoke("find_words", { path, words }),
  leavePrivate: () => invoke("leave_private"),
  hide(asked, tell) {
    const news = new Channel<News>();
    news.onmessage = tell;
    return invoke("hide", { asked, news });
  },
  names(paths, tell) {
    const news = new Channel<Found>();
    news.onmessage = tell;
    return invoke("names", { paths, news });
  },
  leaveNames: () => invoke("leave_names"),
  rename: (files) => invoke("rename", { files }),
  formats: () => invoke("formats"),
  folders: () => invoke("folders"),
  changeFolders: (rules) => invoke("change_folders", { rules }),
  convertThere: (id) => invoke("convert_there", { id }),
  stopThere: () => invoke("stop_there"),
  onTended: (tell) => onEvent("tended", tell),
  stop: () => invoke("stop"),
  chooseFiles: () => invoke("choose_files"),
  beside: (path) => invoke("beside", { path }),
  line: (path) => invoke("line", { path }),
  voices: () => invoke("voices"),
  cares: () => invoke("cares"),
  async code(path, sort) {
    const { link, picture } = await invoke<Code>("code", { path, sort });
    return { link, picture: URL.createObjectURL(new Blob([picture], { type: "image/svg+xml" })) };
  },
  chooseFolder: () => invoke("choose_folder"),
  reveal: (paths) => invoke("reveal", { paths }),
  settings: () => invoke("settings"),
  about: () => invoke("about"),
  changeSettings: ({ folders, ...others }) => invoke("change_settings", { settings: { ...others, folders: folders.map((folder) => folder.path) } }),
  history: () => invoke("history"),
  undo: (id) => invoke("undo", { id }),
  slips: () => invoke("slips"),
  mend: (path, ending) => invoke("mend", { path, ending }),
  leave: (path) => invoke("leave", { path }),
  onChanged: (tell) => onEvent("changed", tell),
  onDrop(over, drop) {
    const listening = getCurrentWebview().onDragDropEvent(({ payload }) => {
      over(payload.type === "enter" || payload.type === "over");
      if (payload.type === "drop") drop(payload.paths);
    });
    return () => void listening.then((end) => end());
  },
  onGiven(take) {
    const ask = () => void invoke<{ files: string[]; wantsTraces: boolean }>("given").then(({ files, wantsTraces }) => take(files, wantsTraces));
    const listening = listen("given", ask);
    void listening.then(ask);
    return () => void listening.then((end) => end());
  },
  minimize: () => void getCurrentWindow().minimize(),
  maximize: () => void getCurrentWindow().toggleMaximize(),
  onMaximized(tell) {
    const ask = () => void getCurrentWindow().isMaximized().then(tell);
    ask();
    const listening = getCurrentWindow().onResized(ask);
    return () => void listening.then((end) => end());
  },
  close: () => void getCurrentWindow().close(),
};

export async function bridge(): Promise<Bridge> {
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) return (await import("./fake.ts")).fake;
  return tauri;
}
