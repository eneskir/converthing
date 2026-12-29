import { actMany, changeChosen, type Item, type Many, type ManyAct, NONE, type Own, wish } from "./many.ts";

export { byFile, slot } from "./many.ts";

/** A page on its way into the one PDF or comic. */
export interface Leaf extends Item {
  /** Its place in the file, from 0 on. */
  number: number;
  /** To the right, in quarters. */
  turns: number;
  /** Stays as it is also when photos of paper are straightened. */
  asItIs: boolean;
}

/** What the pages can become. */
export const BOOKS = ["pdf", "cbz"] as const;

export interface Book extends Many<Leaf> {
  ending: typeof BOOKS[number];
  straightens: boolean;
  searchable: boolean;
}

export const EMPTY_BOOK: Book = { ...NONE, ending: "pdf", straightens: false, searchable: false };

export type BookAct =
  | ManyAct
  | { do: "turn"; by: 1 | -1 }
  | { do: "become"; ending: Book["ending"] }
  | { do: "leave"; asItIs: boolean }
  | { do: "straighten"; is: boolean }
  | { do: "searchable"; is: boolean };

const OWN: Own<Book> = { empty: EMPTY_BOOK, leaf: (place) => ({ ...place, turns: 0, asItIs: false }) };

export function actBook(book: Book, action: BookAct): Book {
  switch (action.do) {
    case "turn":
      return changeChosen(book, (leaf) => ({ ...leaf, turns: (leaf.turns + action.by + 4) % 4 }));
    case "become":
      return wish(book, { ending: action.ending });
    case "leave":
      return changeChosen(book, (leaf) => (leaf.asItIs === action.asItIs ? leaf : { ...leaf, asItIs: action.asItIs }));
    case "straighten":
      return wish(book, { straightens: action.is });
    case "searchable":
      return wish(book, { searchable: action.is });
    default:
      return actMany(book, action, OWN);
  }
}
