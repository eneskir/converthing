import { useEffect, useState } from "react";

import type { Bridge, Voice } from "./bridge.ts";
import { Picker } from "./Picker.tsx";
import type { act, Row } from "./rows.ts";
import { language, words } from "./words.ts";

/** Without the name of the maker, which all of them have. */
const short = (name: string) => name.replace(/^Microsoft /, "");

/** Who reads a document out. */
export function VoiceField({ bridge, row, isDisabled, change }: { bridge: Bridge; row: Row; isDisabled: boolean; change: React.Dispatch<Parameters<typeof act>[1]> }) {
  const [voices, setVoices] = useState<Voice[]>([]);
  useEffect(() => {
    let isHere = true;
    void bridge.voices().catch(() => []).then((found) => { if (isHere) setVoices(found); });
    return () => { isHere = false; };
  }, [bridge]);
  if (voices.length < 2) return null;
  const called = new Intl.DisplayNames(language, { type: "language" });
  const shown = row.voice === null ? words.voice.own : short(row.voice);
  return (
    <div className="line voice">
      <span>{words.voice.title}</span>
      <Picker
        label={`${words.voice.title}${words.marks.colon}${shown}`} shown={shown} look={row.voice === null ? "pick more" : "pick more chosen"} current={row.voice} isChanged={false} isDisabled={isDisabled}
        choices={[{ ending: null, told: words.voice.own, note: words.voice.ownSays }, ...voices.map(({ name, language }) => ({ ending: name, told: short(name), note: called.of(language) }))]}
        choose={(voice) => change({ do: "voice", id: row.id, voice })}
      />
    </div>
  );
}
