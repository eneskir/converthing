import { Channel, invoke } from "@tauri-apps/api/core";

export interface Sheet {
  /** An address of the sheet in its own size. */
  picture: string;
  /** How many pictures stand on it, or null when that cannot be chosen. */
  count: number | null;
}

/** What the window shows of the pictures that come out of a video. */
export interface StillsBridge {
  /** An address of the picture that is shown at this second. */
  at(path: string, second: number, longest: number): Promise<string>;
  /** The one that shows best what is in the video, and its second. */
  best(path: string, longest: number): Promise<{ second: number; picture: string }>;
  /** How many there are with one every so many seconds. */
  count(path: string, every: number, part: [number, number | null] | null): Promise<number>;
  /** `count`: how many pictures stand on it; null leaves that to the converter. */
  sheet(path: string, count: number | null, tell: (done: number) => void): Promise<Sheet>;
}

const addressOf = (picture: BlobPart) => URL.createObjectURL(new Blob([picture], { type: "image/webp" }));

/** A number and, behind its eight bytes, a picture. */
const numbered = (bytes: ArrayBuffer): [number, string] => [new DataView(bytes).getFloat64(0, true), addressOf(bytes.slice(8))];

export const stills: StillsBridge = {
  at: async (path, second, longest) => addressOf(await invoke<ArrayBuffer>("still", { path, second, longest })),
  async best(path, longest) {
    const [second, picture] = numbered(await invoke<ArrayBuffer>("best_still", { path, longest }));
    return { second, picture };
  },
  count: (path, every, part) => invoke("count_stills", { path, every, part }),
  async sheet(path, count, tell) {
    const news = new Channel<number>();
    news.onmessage = tell;
    const [found, picture] = numbered(await invoke<ArrayBuffer>("contact_sheet", { path, count, news }));
    return { picture, count: found || null };
  },
};
