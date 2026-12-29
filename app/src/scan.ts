/** A word of a scan by its place: its page, its line and its place in that. */
export interface At {
  page: number;
  line: number;
  word: number;
}

/** What somebody wrote in the place of a word, or that it was read right. */
export interface Fix extends At {
  text: string;
}

export interface SeenWord {
  line: number;
  word: number;
  text: string;
  /** What it may say too, when it was hard to read. */
  other: string | null;
  /** In points of the page once it stands upright. */
  left: number;
  width: number;
  base: number;
  size: number;
  isBold: boolean;
  /** Where it is in the picture of the page: from the left, from the top, how wide and how high, as shares of that. */
  place: [number, number, number, number];
}

export interface SeenPage {
  page: number;
  width: number;
  height: number;
  language: string;
  /** The font its letters are nearest to, or empty. */
  family: string;
  words: SeenWord[];
  rules: [number, number, number, number][];
}

export interface Seen {
  /** Those that can be read here. */
  languages: string[];
  /** The pages that are pictures. */
  pages: SeenPage[];
}

/** What is wished for the pages of a file that are read as pictures. */
export interface Reading {
  /** Null: the one that is found. */
  language: string | null;
  fixes: Fix[];
  /** Whether the lines end where they do in the scan. */
  keepsLines: boolean;
}

export const AS_READ: Reading = { language: null, fixes: [], keepsLines: true };

export const isAt = (one: At, other: At) => one.page === other.page && one.line === other.line && one.word === other.word;

export const fixOf = (fixes: Fix[], at: At) => fixes.find((fix) => isAt(fix, at));

/** The words that were hard to read and that nobody has looked at yet, in their order. */
export const hard = ({ pages }: Seen, fixes: Fix[]): At[] =>
  pages.flatMap(({ page, words }) => words.filter(({ other }) => other !== null).map(({ line, word }) => ({ page, line, word }))).filter((at) => !fixOf(fixes, at));

/** The next of them after a word, or the first one again; null when there is none. */
export function nextHard(seen: Seen, fixes: Fix[], at: At): At | null {
  const left = hard(seen, fixes);
  const isLater = (one: At) => one.page - at.page || one.line - at.line || one.word - at.word;
  return left.find((one) => isLater(one) > 0) ?? left[0] ?? null;
}

/** With what somebody wrote for a word. */
export const withFix = (fixes: Fix[], fix: Fix): Fix[] => [...fixes.filter((one) => !isAt(one, fix)), fix];

export const wordAt = ({ pages }: Seen, at: At) => pages.find(({ page }) => page === at.page)?.words.find(({ line, word }) => line === at.line && word === at.word);

/** The languages by their names, as the language of the window calls them. */
export function nameOfLanguage(tag: string, language: string): string {
  const name = new Intl.DisplayNames([language], { type: "language" }).of(tag) ?? tag;
  return name.slice(0, 1).toLocaleUpperCase(language) + name.slice(1);
}
