import { useState } from "react";

import type { What } from "./bridge.ts";
import { Picker } from "./Picker.tsx";
import { canBeMended, type Desk, isLimited, isPicture, isRepaired, isSound, isTouched, type Row } from "./rows.ts";
import { plain, words } from "./words.ts";

const STILLS = new Set(["jpg", "png", "webp", "avif", "tif", "bmp"]);
const FONTS = new Set(["ttf", "otf", "woff", "woff2"]);
const PALETTES = new Set(["ase", "aco", "act", "gpl", "css"]);
const PRINTS = new Set(["pdf", "png", "svg"]);

/** What somebody chooses this ending for. `own`: what the file is, when the choice is for one kind. */
export function purpose(ending: string, family: What["family"] | null, own?: string): string | undefined {
  if (own === "url" && PRINTS.has(ending)) return words.asCode;
  if (own && FONTS.has(own) && PRINTS.has(ending)) return words.letterSheet;
  if (own && PALETTES.has(own) && PRINTS.has(ending)) return words.colourChart;
  if (family === "video" && STILLS.has(ending)) return words.oneStill;
  if (family === "video" && isSound(ending)) return words.soundOnly;
  if (family === "sound" && isPicture(ending)) return words.carriesSound;
  if (family === "picture" && isSound(ending)) return words.carriesPicture;
  return words.purpose[ending];
}

/** What becomes of a file that is given its own ending. */
export const kept = (row: Row, desk: Desk) => (isLimited(row, desk) || row.cut || isTouched(row) ? null : isRepaired(row) ? words.isRepaired : row.file.what && canBeMended(row.file.what) ? words.isMended : words.asItIs);

interface Props {
  name: string;
  current: string;
  /** The ending on the name of the file, when that is not what the file is. */
  wrong: string | null;
  /** What to say of the ending that the file has now, or null when it means something else than that. */
  own: string | null;
  isChanged: boolean;
  isDisabled: boolean;
  tabIndex: number;
  family: What["family"] | null;
  endings: string[];
  /** What the file is now. */
  kind: string;
  /** The other files for which the choice can hold too. */
  others: () => number[];
  choose: (ending: string, others: number[]) => void;
}

/** The ending of a file is what is clicked to change it. */
export function Endings({ name, current, wrong, own, isChanged, isDisabled, tabIndex, family, endings, kind, others, choose }: Props) {
  const [found, setFound] = useState<number[]>([]);
  const [isForAll, setIsForAll] = useState(false);
  const look = isChanged ? "ending mark" : wrong !== null ? "ending wrong" : "ending";
  const shown = plain(isChanged ? current : (wrong ?? current));
  if (endings.length < 2 || !endings.includes(current)) return <span className={look}>{shown}</span>;
  return (
    <Picker
      label={words.becomes(shown, name)} shown={shown} look={look} current={current} isChanged={isChanged} isDisabled={isDisabled} tabIndex={tabIndex}
      choices={endings.map((ending) => ({ ending, told: plain(ending), note: ending === kind && own !== null ? own : purpose(ending, family, kind) }))}
      above={found.length > 0 && <label><input type="checkbox" checked={isForAll} onChange={() => setIsForAll(!isForAll)} />{words.forAll(found.length, kind)}</label>}
      onOpen={() => { setFound(others()); setIsForAll(false); }}
      choose={(ending) => choose(ending!, isForAll ? found : [])}
    />
  );
}
