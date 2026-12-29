import { useEffect, useState } from "react";

import type { Bridge } from "./bridge.ts";
import { Picker } from "./Picker.tsx";
import type { act, Desk, Row } from "./rows.ts";
import { canTake, offered, subtitleOf } from "./titles.ts";
import { words } from "./words.ts";
import "./titles.css";

/** Stands among the choices for a file that is still to be found. */
const OTHER = "?";

interface Props {
  bridge: Bridge;
  row: Row;
  desk: Desk;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

export function SubtitleField({ bridge, row, desk, isDisabled, change }: Props) {
  const { id, file: { path } } = row;
  const [beside, setBeside] = useState<string[]>([]);
  useEffect(() => {
    let isHere = true;
    void bridge.beside(path).then((found) => { if (isHere) setBeside(found); }, () => undefined);
    return () => { isHere = false; };
  }, [bridge, path]);
  const chosen = subtitleOf(row, desk);
  const found = offered(path, beside, desk.rows, chosen);
  const shown = found.find((one) => one.path === chosen)?.told ?? words.noSubtitles;
  const choose = async (wanted: string | null) => {
    if (wanted !== OTHER) return change({ do: "subtitle", id, file: wanted });
    const [file] = await bridge.chooseFiles();
    // A file without a line in it is no subtitle.
    if (file && await bridge.line(file).catch(() => null) !== null) change({ do: "subtitle", id, file });
  };
  return (
    <div className="line">
      <span>{words.subtitles}</span>
      <Picker
        label={`${words.subtitles}${words.marks.colon}${shown}`} shown={shown} look={`pick subtitle${chosen ? " mark" : ""}`}
        current={chosen} isChanged={chosen !== null} isDisabled={isDisabled || !canTake(row, desk)}
        choices={[...found.map((one) => ({ ending: one.path, told: one.told })), { ending: OTHER, told: words.chooseSubtitle }, { ending: null, told: words.noSubtitles }]}
        choose={(wanted) => void choose(wanted)}
      />
    </div>
  );
}

/** One line of the chosen subtitles, where a player would show it on the picture. */
export function Said({ bridge, row, desk }: { bridge: Bridge; row: Row; desk: Desk }) {
  const file = subtitleOf(row, desk);
  const [line, setLine] = useState<{ file: string; text: string | null }>();
  useEffect(() => {
    if (!file) return undefined;
    let isHere = true;
    void bridge.line(file).then((text) => { if (isHere) setLine({ file, text }); }, () => undefined);
    return () => { isHere = false; };
  }, [bridge, file]);
  const size = row.measures?.size;
  if (!file || line?.file !== file || !line.text || !size) return null;
  return (
    <div className="said" style={{ "--ratio": size[0] / size[1] } as React.CSSProperties}>
      <p><span>{line.text}</span></p>
    </div>
  );
}
