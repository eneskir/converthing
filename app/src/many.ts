import type { Loss, News, Why } from "./bridge.ts";
import { after, type Row, type State } from "./rows.ts";

/** Something that stands in the grid: a page, or a picture. */
export interface Item {
  id: number;
  /** The row of its file. */
  row: number;
}

/** Several things on their way into one file. */
export interface Many<T extends Item> {
  leaves: T[];
  nextId: number;
  /** The rows whose things came in, also when all of them were taken out again. */
  known: number[];
  /** Files with nothing that can go in, and why. */
  refused: { row: number; why: Why }[];
  chosen: number[];
  /** Where the keyboard is, and where a row of things chosen with Shift begins. */
  at: number | null;
  from: number | null;
  /** Null: after the first file. */
  name: string | null;
  under: number | null;
  /** How they stood before each change. */
  past: T[][];
  state: State;
  /** The row of the file that made it fail. */
  guilty: number | null;
}

export const NONE: Many<never> = { leaves: [], nextId: 1, known: [], refused: [], chosen: [], at: null, from: null, name: null, under: null, past: [], state: { is: "waiting" }, guilty: null };

export type Way = "alone" | "more" | "upTo";

export type ManyAct =
  | { do: "come"; files: { row: number; count: number; why: Why | null }[] }
  /** Only these files are still in the list. */
  | { do: "keep"; rows: number[] }
  | { do: "choose"; id: number; way: Way }
  | { do: "chooseAll"; is: boolean }
  /** Puts the chosen ones before this one, or at the end. */
  | { do: "move"; before: number | null }
  /** One place on or back. */
  | { do: "step"; by: 1 | -1 }
  | { do: "remove" }
  | { do: "undo" }
  | { do: "name"; name: string | null }
  | { do: "limit"; under: number | null }
  | { do: "begin" }
  | { do: "news"; news: News };

type Any = Many<Item>;
type LeafOf<M extends Any> = M["leaves"][number];

/** What is different for each kind of file that is made. */
export interface Own<M extends Any> {
  empty: M;
  /** `number`: its place in the file, from 0 on. */
  leaf: (place: Item & { number: number }) => LeafOf<M>;
}

const isBusy = ({ state }: Any) => state.is === "working";
const isSame = (one: Item[], other: Item[]) => one.length === other.length && one.every((leaf, place) => leaf === other[place]);
const isChosenIn = ({ chosen }: Any) => ({ id }: Item) => chosen.includes(id);

function arrange<M extends Any>(many: M, leaves: LeafOf<M>[], others: Partial<Any> = {}): M {
  return isSame(leaves, many.leaves) ? many : { ...many, leaves, past: [...many.past, many.leaves], state: { is: "waiting" }, ...others };
}

/** Changes what is chosen. A leaf that comes back as it was is no change. */
export function changeChosen<M extends Any>(many: M, change: (leaf: LeafOf<M>) => LeafOf<M>): M {
  const isChosen = isChosenIn(many);
  return isBusy(many) ? many : arrange(many, many.leaves.map((leaf) => (isChosen(leaf) ? change(leaf) : leaf)));
}

/** Changes what holds for all of it. */
export const wish = <M extends Any>(many: M, wishes: Partial<M>): M => (isBusy(many) ? many : { ...many, ...wishes, state: { is: "waiting" } });

export function actMany<M extends Any>(many: M, action: ManyAct, { empty, leaf: make }: Own<M>): M {
  const isChosen = isChosenIn(many);
  if (isBusy(many) && action.do !== "news") return many;
  switch (action.do) {
    case "come": {
      const files = action.files.filter(({ row }) => !many.known.includes(row));
      if (files.length === 0) return many;
      let nextId = many.nextId;
      const fresh = files.flatMap(({ row, count }) => Array.from({ length: count }, (_, number) => make({ id: nextId++, row, number })));
      const refused = files.flatMap(({ row, why }) => (why ? [{ row, why }] : []));
      const leaves = [...many.leaves, ...fresh];
      return {
        ...many, leaves, nextId, known: [...many.known, ...files.map(({ row }) => row)], refused: [...many.refused, ...refused],
        // What came later is not taken back by going back.
        past: many.past.map((before) => [...before, ...fresh]), at: many.at ?? leaves[0]?.id ?? null, state: fresh.length > 0 ? { is: "waiting" } : many.state,
      };
    }
    case "keep": {
      const isLeft = ({ row }: { row: number }) => action.rows.includes(row);
      if (many.known.every((row) => action.rows.includes(row))) return many;
      const leaves = many.leaves.filter(isLeft);
      // Other files become another one: the name and the wishes for the last one do not hold for it.
      if (leaves.length === 0) return { ...empty, nextId: many.nextId };
      return {
        ...many, leaves, known: many.known.filter((row) => action.rows.includes(row)), refused: many.refused.filter(isLeft), chosen: [], at: leaves[0]?.id ?? null, from: null,
        past: many.past.map((before) => before.filter(isLeft)), state: { is: "waiting" },
      };
    }
    case "choose": {
      const { id, way } = action;
      const ids = many.leaves.map((leaf) => leaf.id);
      if (way === "more") return { ...many, at: id, from: id, chosen: many.chosen.includes(id) ? many.chosen.filter((one) => one !== id) : [...many.chosen, id] };
      if (way === "alone" || many.from === null || !ids.includes(many.from)) return { ...many, at: id, from: id, chosen: [id] };
      const [first, last] = [ids.indexOf(many.from), ids.indexOf(id)].toSorted((one, other) => one - other);
      return { ...many, at: id, chosen: ids.slice(first, last! + 1) };
    }
    case "chooseAll":
      return { ...many, chosen: action.is ? many.leaves.map(({ id }) => id) : [] };
    case "move": {
      const moved = many.leaves.filter(isChosen);
      const rest = many.leaves.filter((leaf) => !isChosen(leaf));
      // The chosen one it was put before moves as well: the next one that stays counts.
      const from = action.before === null ? -1 : many.leaves.findIndex(({ id }) => id === action.before);
      const next = from < 0 ? undefined : many.leaves.slice(from).find((leaf) => !isChosen(leaf));
      const at = next ? rest.indexOf(next) : rest.length;
      return arrange(many, rest.toSpliced(at, 0, ...moved));
    }
    case "step": {
      const leaves = [...many.leaves];
      const places = leaves.flatMap((leaf, place) => (isChosen(leaf) ? [place] : []));
      const isAtEnd = action.by === 1 ? places.at(-1) === leaves.length - 1 : places[0] === 0;
      if (isAtEnd) return many;
      for (const place of action.by === 1 ? places.toReversed() : places) [leaves[place], leaves[place + action.by]] = [leaves[place + action.by]!, leaves[place]!];
      return arrange(many, leaves);
    }
    case "remove": {
      const place = many.leaves.findIndex(isChosen);
      const leaves = many.leaves.filter((leaf) => !isChosen(leaf));
      return arrange(many, leaves, { chosen: [], from: null, at: (leaves[place] ?? leaves.at(-1))?.id ?? null });
    }
    case "undo": {
      const leaves = many.past.at(-1);
      if (!leaves) return many;
      const ids = new Set(leaves.map(({ id }) => id));
      const at = many.at !== null && ids.has(many.at) ? many.at : leaves[0]?.id ?? null;
      return { ...many, leaves, past: many.past.slice(0, -1), chosen: many.chosen.filter((id) => ids.has(id)), at, state: { is: "waiting" } };
    }
    case "name":
      return { ...many, name: action.name, state: { is: "waiting" } };
    case "limit":
      return { ...many, under: action.under, state: { is: "waiting" } };
    case "begin":
      return { ...many, state: { is: "working", done: 0 } };
    case "news":
      // What is told on the way may come later than the end.
      return isBusy(many) ? { ...many, state: after(action.news), guilty: action.news.is === "failed" ? (many.leaves[action.news.place]?.row ?? null) : null } : many;
  }
}

/** Between which ones of a grid of equal cells the pointer is. */
export function slot(x: number, y: number, grid: { columns: number; across: number; down: number; count: number }): { place: number; row: number; column: number } {
  const { columns, across, down, count } = grid;
  const last = Math.max(0, Math.ceil(count / columns) - 1);
  const row = Math.min(Math.max(Math.floor(y / down), 0), last);
  const inRow = Math.min(columns, count - row * columns);
  const column = Math.min(Math.max(Math.round(x / across), 0), inRow);
  return { place: row * columns + column, row, column };
}

export const nameOf = ({ file }: Row): string => (file.ending ? `${file.name}.${file.ending}` : file.name);

/** The losses under the names of their files; what holds for all of it comes first. */
export const byFile = (losses: Loss[]): [string, string[]][] =>
  [...Map.groupBy(losses, ({ layer }) => layer)].map(([file, of]): [string, string[]] => [file, of.map(({ what }) => what)]).toSorted(([one], [other]) => Number(one !== "") - Number(other !== ""));
