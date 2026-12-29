import type { News } from "./bridge.ts";
import { after, type State } from "./rows.ts";

/** What is looked for without being asked, in the order it is shown. */
export const KINDS = ["name", "address", "email", "phone", "account", "date"] as const;
export type Kind = typeof KINDS[number];

/** A part of a page, in shares of its width and height from the upper left corner on. */
export interface Place {
  page: number;
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface Mark {
  /** `own`: what somebody typed. */
  what: Kind | "own";
  text: string;
  places: Place[];
}

/** Words that somebody typed, and where they stand. */
export interface Wanted {
  text: string;
  marks: Mark[];
  /** Whether the marks are those of this text. */
  isPlaced: boolean;
}

export interface Hiding {
  /** Null until the file is read. */
  marks: Mark[] | null;
  pages: number;
  /** Kinds of which all is covered, but what somebody left out by hand. */
  kinds: Kind[];
  /** Marks that are the other way round than their kind. */
  turned: string[];
  words: Wanted[];
  /** Not finished yet, but covered already. */
  typed: Wanted;
  areas: Place[];
  page: number;
  isMarking: boolean;
  isResult: boolean;
  state: State;
}

const NOTHING: Wanted = { text: "", marks: [], isPlaced: true };

/** Dates are seldom private, and a letter without them says little. */
export const EMPTY_HIDING: Hiding = {
  marks: null, pages: 1, kinds: KINDS.filter((kind) => kind !== "date"), turned: [], words: [], typed: NOTHING, areas: [], page: 0, isMarking: false, isResult: false, state: { is: "waiting" },
};

export type HidingAct =
  | { do: "open" }
  | { do: "found"; pages: number; marks: Mark[] }
  | { do: "kind"; kind: Kind; isOn: boolean }
  | { do: "turn"; mark: Mark }
  | { do: "type"; text: string }
  /** Where the words stand that were typed, if they still are the same. */
  | { do: "placed"; text: string; marks: Mark[] }
  | { do: "add" }
  | { do: "drop"; text: string }
  | { do: "area"; place: Place }
  | { do: "clear"; place: Place }
  | { do: "page"; page: number }
  | { do: "marking"; is: boolean }
  | { do: "result"; is: boolean }
  | { do: "begin" }
  | { do: "news"; news: News };

export const keyOf = ({ what, places }: Mark) => [what, ...places.map(({ page, left, top }) => `${page} ${left.toFixed(4)} ${top.toFixed(4)}`)].join(" ");

export const isOn = ({ kinds, turned }: Hiding, mark: Mark) => mark.what === "own" || kinds.includes(mark.what) !== turned.includes(keyOf(mark));

export const ofKind = ({ marks }: Hiding, kind: Kind) => (marks ?? []).filter(({ what }) => what === kind);

const own = ({ words, typed }: Hiding) => [...words, typed].flatMap(({ marks }) => marks);

/** All that is covered. */
export const covered = (hiding: Hiding): Mark[] => [...(hiding.marks ?? []).filter((mark) => isOn(hiding, mark)), ...own(hiding)];

export const places = (hiding: Hiding): Place[] => [...covered(hiding).flatMap((mark) => mark.places), ...hiding.areas];

/** A name that is covered on the pages must not stand in the name of the file. */
export function tellsName(hiding: Hiding, file: string): boolean {
  const SHORTEST = 3;
  const plain = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").replace(/ı/g, "i").toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((word) => word.length >= SHORTEST);
  const said = new Set(plain(file.normalize("NFC").replace(/İ/g, "I")));
  return covered(hiding).filter(({ what }) => what === "name" || what === "own").some(({ text }) => plain(text.replace(/İ/g, "I")).some((word) => said.has(word)));
}

/** The result is of what was covered then. */
const changed = (hiding: Hiding, by: Partial<Hiding>): Hiding => ({ ...hiding, ...by, state: { is: "waiting" } });

export function actHiding(hiding: Hiding, action: HidingAct): Hiding {
  const { kinds, turned, words, typed, areas } = hiding;
  switch (action.do) {
    case "open":
      return EMPTY_HIDING;
    case "found":
      return { ...hiding, marks: action.marks, pages: action.pages };
    case "kind": {
      const mine = new Set(ofKind(hiding, action.kind).map(keyOf));
      const others = kinds.filter((kind) => kind !== action.kind);
      return changed(hiding, { kinds: action.isOn ? [...others, action.kind] : others, turned: turned.filter((key) => !mine.has(key)) });
    }
    case "turn": {
      const key = keyOf(action.mark);
      return changed(hiding, { turned: turned.includes(key) ? turned.filter((one) => one !== key) : [...turned, key] });
    }
    case "type":
      return changed(hiding, { typed: action.text.trim() === "" ? { ...NOTHING, text: action.text } : { text: action.text, marks: typed.marks, isPlaced: false } });
    case "placed": {
      const placed = (one: Wanted) => (one.text === action.text || one.text === action.text.trim() ? { ...one, marks: action.marks, isPlaced: true } : one);
      return { ...hiding, typed: placed(typed), words: words.map(placed) };
    }
    case "add": {
      const text = typed.text.trim();
      if (text === "") return hiding;
      return { ...hiding, words: [...words.filter((one) => one.text !== text), { ...typed, text }], typed: NOTHING };
    }
    case "drop":
      return changed(hiding, { words: words.filter(({ text }) => text !== action.text) });
    case "area":
      return changed(hiding, { areas: [...areas, action.place] });
    case "clear":
      return changed(hiding, { areas: areas.filter((place) => place !== action.place) });
    case "page":
      return { ...hiding, page: Math.min(Math.max(action.page, 0), hiding.pages - 1) };
    case "marking":
      return { ...hiding, isMarking: action.is, isResult: hiding.isResult && !action.is };
    case "result":
      return { ...hiding, isResult: action.is, isMarking: hiding.isMarking && !action.is };
    case "begin":
      return { ...hiding, isMarking: false, state: { is: "working", done: 0 } };
    case "news":
      // What is told on the way may come later than the end.
      if (action.news.is === "working" && hiding.state.is !== "working") return hiding;
      return { ...hiding, state: after(action.news), isResult: hiding.isResult || action.news.is === "done" };
  }
}
