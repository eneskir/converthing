import * as de from "./languages/de.ts";
import * as en from "./languages/en.ts";
import * as es from "./languages/es.ts";
import * as fr from "./languages/fr.ts";
import * as pt from "./languages/pt.ts";
import * as tr from "./languages/tr.ts";
import * as zh from "./languages/zh.ts";
import { translator } from "./losses.ts";
import { exact, told } from "./size.ts";
import { plainClock } from "./stills.ts";

/** In the order of their own names, which is how a list of languages is read. */
export const LANGUAGES = { de: "Deutsch", en: "English", es: "Español", fr: "Français", pt: "Português", tr: "Türkçe", zh: "中文" } as const;
export type Language = keyof typeof LANGUAGES;

const LOSSES = { de: de.losses, en: null, es: es.losses, fr: fr.losses, pt: pt.losses, tr: tr.losses, zh: zh.losses };
const WORDS: Record<Language, en.Words> = { de: de.words, en: en.words, es: es.words, fr: fr.words, pt: pt.words, tr: tr.words, zh: zh.words };
/** Portuguese and Chinese are written in more than one way; these are the ones used here. */
const TAGS: Partial<Record<Language, string>> = { pt: "pt-BR", zh: "zh-CN" };

export let language: Language = "en";
export let words: en.Words = en.words;
/** A sentence of the converter in the chosen language. */
export let said: (sentence: string) => string = (sentence) => sentence;

const isKnown = (name: string): name is Language => Object.hasOwn(LANGUAGES, name);

/** From here on everything is said in this language; without one, in that of Windows. */
export function speak(chosen: Language | null) {
  const windows = navigator.language.toLowerCase().split("-")[0]!;
  language = [chosen, windows, "en"].find((name): name is Language => name !== null && isKnown(name))!;
  words = WORDS[language];
  const losses = LOSSES[language];
  said = losses ? translator(losses, words.times) : (sentence) => sentence;
  document.documentElement.lang = TAGS[language] ?? language;
}

/** The colours follow; without a choice they are those of Windows. */
export function look(chosen: "light" | "dark" | null) {
  document.documentElement.style.colorScheme = chosen ?? "light dark";
}

export const day = (when: number): string => new Date(when).toLocaleString(TAGS[language] ?? language, { dateStyle: "medium", timeStyle: "short" });
/** What an archive becomes whose files go into a folder; it stands among the endings. */
export const FOLDER = "folder";
/** An ending as it stands in a name. */
export const plain = (name: string): string => (name === FOLDER ? words.asFolder : name);
export const ending = (name: string): string =>
  name === "webp" ? "WebP" : name === "webm" ? "WebM" : name === FOLDER ? words.asFolder.replace(/^./u, (letter) => letter.toLocaleUpperCase(language)) : name.toUpperCase();
export const size = (bytes: number): string => told(bytes, language);
/** The size that somebody wrote. */
export const limit = (bytes: number): string => exact(bytes, language);

export const duration = (whole: number): string => plainClock(Math.round(whole), language);
