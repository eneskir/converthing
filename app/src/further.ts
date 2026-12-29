import type { What } from "./bridge.ts";

const KEY = "further-";

/** The ending that was last chosen from behind the button, for files of this family. */
export const lastFurther = (family: What["family"]): string | null => localStorage.getItem(KEY + family);

export const noteFurther = (family: What["family"], ending: string) => localStorage.setItem(KEY + family, ending);
