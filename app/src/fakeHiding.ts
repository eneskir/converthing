/** A letter to look at the page on which text is blacked out. Never part of the program. */
import type { Bridge } from "./bridge.ts";
import type { Kind, Mark } from "./hiding.ts";

/** Words, where they stand on a sheet of 595 by 842, their size, and what they tell. */
export const LETTER: [string, number, number, number, Kind?][] = [
  ["Name Surname", 62, 90, 12, "name"], ["12 Example Street", 62, 108, 12, "address"], ["name@example.com", 62, 126, 12, "email"], ["555 0100", 62, 144, 12, "phone"],
  ["14 March 2026", 445, 90, 12, "date"], ["Repair of the front window", 62, 205, 20], ["Dear", 62, 240, 12], ["Name Surname", 92, 240, 12, "name"],
  ["Thank you for your visit on", 62, 270, 12], ["9 March", 214, 270, 12, "date"], ["The sash on the left side has to be replaced, the glass can stay.", 62, 288, 12],
  ["New larch frame, 640.00", 62, 330, 12], ["Fitting and paint, 285.50", 62, 354, 12], ["Total, 925.50", 62, 378, 12],
  ["Please pay the first half to the account", 62, 430, 12], ["00 0000 0000 0000", 288, 430, 12, "account"], ["before the work begins.", 62, 448, 12],
  ["With kind regards,", 62, 490, 12], ["Name Surname", 62, 508, 12, "name"],
];
export const [WIDE, HIGH] = [595, 842];
export const FONT = "Georgia, serif";
const wait = (time: number) => new Promise((done) => setTimeout(done, time));

const placed = (words: string, before: string, [, x, y, size]: typeof LETTER[number]) => {
  const context = new OffscreenCanvas(1, 1).getContext("2d")!;
  context.font = `${size}px ${FONT}`;
  const [from, width] = [context.measureText(before).width, context.measureText(words).width];
  return { page: 0, left: (x + from - 1) / WIDE, top: (y - size) / HIGH, width: (width + 2) / WIDE, height: (size * 1.4) / HIGH };
};

export async function letter(longest: number): Promise<string> {
  const scale = longest / HIGH;
  const canvas = new OffscreenCanvas(WIDE * scale, longest);
  const context = canvas.getContext("2d")!;
  context.scale(scale, scale);
  context.fillStyle = "#fff";
  context.fillRect(0, 0, WIDE, HIGH);
  context.fillStyle = "#1b1b1b";
  for (const [words, x, y, size] of LETTER) {
    context.font = `${size}px ${FONT}`;
    context.fillText(words, x, y);
  }
  return URL.createObjectURL(await canvas.convertToBlob());
}

export const hides: Pick<Bridge, "findPrivate" | "findWords" | "leavePrivate"> = {
  async findPrivate(path, tell) {
    for (let done = 0; done < 1; done += 0.2) {
      tell(done);
      await wait(120);
    }
    const marks = LETTER.flatMap((line): Mark[] => (line[4] ? [{ what: line[4], text: line[0], places: [placed(line[0], "", line)] }] : []));
    return { pages: path.includes("garden") ? 4 : 1, marks };
  },
  async findWords(_, words) {
    const wanted = words.trim().toLowerCase();
    return LETTER.flatMap((line): Mark[] => {
      const at = line[0].toLowerCase().indexOf(wanted);
      return at < 0 ? [] : [{ what: "own", text: words, places: [placed(line[0].slice(at, at + wanted.length), line[0].slice(0, at), line)] }];
    });
  },
  leavePrivate: async () => undefined,
};
