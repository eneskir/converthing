import type { Losses } from "./languages/en.ts";

/** What the converter says of a layer that somebody took out. */
export const LEFT_OUT = "left out as asked";

const escaped = (text: string) => text.replace(/[.*+?^$()|[{}]/g, (letter) => `[${letter === "^" ? "" : letter}]`);

/** Says a sentence of the converter in another language, or leaves it as it is when it is not in the list. */
export function translator(losses: Losses, times: (count: number) => string): (sentence: string) => string {
  const rules = Object.entries(losses).map(([english, other]) => ({
    matches: new RegExp(`^${english.split("{}").map(escaped).join("(.+)")}$`),
    other: other.split("{}"),
  }));
  return (sentence) => {
    const [, once = sentence, count] = /^(.*) [(]([0-9]+) times[)]$/.exec(sentence) ?? [];
    // The longest sentence is the closest one: «{} left out» would take many others.
    const found = rules.map(({ matches, other }) => ({ parts: matches.exec(once), other })).filter(({ parts }) => parts);
    const best = found.sort((one, other) => one.parts!.length - other.parts!.length)[0];
    if (!best) return sentence;
    const told = best.other.map((piece, place) => (place === 0 ? "" : (best.parts![place] ?? "")) + piece).join("");
    return count ? `${told}${times(Number(count))}` : told;
  };
}
