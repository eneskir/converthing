/** Something in a list that can be found by what somebody types. */
export interface Findable {
  told: string;
  note?: string;
  /** Other words for it that are not shown. */
  also?: string;
}

/** Without capitals, accents and dots, so that nobody has to type those. */
export const folded = (text: string, language: string): string =>
  text.toLocaleLowerCase(language).normalize("NFD").replace(/\p{M}/gu, "").replaceAll("ı", "i").replaceAll("ß", "ss");

const SHORTEST = 3;

/** A word is met by its beginning, and one with an ending of its language, «kareler», by what it begins with, «kare». */
function meets(term: string, { whole, words }: { whole: string; words: string[] }): boolean {
  if (/[^\p{Script=Latin}\p{N}\p{P}]/u.test(term)) return whole.includes(term);
  return words.some((word) => word.startsWith(term) || (word.length >= SHORTEST && term.startsWith(word)));
}

function read(text: string, language: string) {
  const whole = folded(text, language);
  return { whole, words: whole.split(/[^\p{L}\p{N}]+/u).filter(Boolean) };
}

/** What is meant by the words typed, the best first, and which of them mean nothing here. Nothing typed finds everything. */
export function find<T extends Findable>(typed: string, all: T[], language: string): { found: T[]; unknown: string[] } {
  const terms = typed.split(/[\s,.;:]+/u).filter(Boolean).map((shown) => ({ shown, term: folded(shown, language) }));
  if (terms.length === 0) return { found: all, unknown: [] };
  const weighed = all.map((one) => {
    const told = read(one.told, language);
    const rest = read(`${one.note ?? ""} ${one.also ?? ""}`, language);
    const met = terms.map(({ term }) => (meets(term, told) ? 2 : meets(term, rest) ? 1 : 0));
    return { one, met, count: met.filter(Boolean).length, weight: met.reduce<number>((sum, value) => sum + value, 0) };
  });
  const unknown = terms.filter((_, at) => weighed.every(({ met }) => met[at] === 0)).map(({ shown }) => shown);
  const wanted = terms.length - unknown.length;
  const found = wanted === 0 ? [] : weighed.filter(({ count }) => count === wanted).sort((one, other) => other.weight - one.weight);
  return { found: found.map(({ one }) => one), unknown };
}
