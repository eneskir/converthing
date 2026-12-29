import type { What } from "./bridge.ts";
import { Icon } from "./Icon.tsx";

/** Stands for a file that has no picture of its own. */
export function Glyph({ family }: { family: What["family"] | null }) {
  return <span className="picture"><Icon shape={family ?? "unknown"} large /></span>;
}
