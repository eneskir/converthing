/** A letter to look at the page of a scan. Never part of the program. */
import type { Bridge } from "./bridge.ts";
import { FONT, HIGH, LETTER, WIDE } from "./fakeHiding.ts";
import type { SeenWord } from "./scan.ts";

const HARD: Record<string, string> = { sash: "sach", larch: "iarch", "285.50": "285.60" };
const wait = (time: number) => new Promise((done) => setTimeout(done, time));

const words = (): SeenWord[] => {
  const context = new OffscreenCanvas(1, 1).getContext("2d")!;
  return LETTER.flatMap(([text, x, base, size], line) => {
    context.font = `${size}px ${FONT}`;
    const wide = (part: string) => context.measureText(part).width;
    const parts = text.split(" ");
    return parts.map((part, word) => {
      const left = x + wide(parts.slice(0, word).map((before) => `${before} `).join(""));
      const width = wide(part);
      return { line, word, text: part, other: HARD[part] ?? null, left, width, base, size, isBold: size > 15, place: [left / WIDE, (base - size * 0.8) / HIGH, width / WIDE, size / HIGH] };
    });
  });
};

export const reads: Pick<Bridge, "readScan" | "leaveScan"> = {
  async readScan(path, language, tell) {
    for (let done = 0; done < 1; done += 0.25) {
      tell(done);
      await wait(150);
    }
    const page = (number: number) => ({ page: number, width: WIDE, height: HIGH, language: language ?? "en", family: "Georgia", words: words(), rules: [336, 360, 384].map((top): [number, number, number, number] => [62, top, 470, 0.6]) });
    return { languages: ["en", "tr", "de"], pages: path.includes("plan") ? [page(0)] : path.includes("garden") ? [page(0), page(2)] : [] };
  },
  leaveScan: async () => undefined,
};
