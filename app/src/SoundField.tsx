import type { Heard } from "./bridge.ts";
import { Picker } from "./Picker.tsx";
import { type act, canBeHeard, type Desk, isSound, result, type Row } from "./rows.ts";
import { language, words } from "./words.ts";

/** What it is in one word or two: its language, how its maker called it, or only its number. */
function named({ language: code, title }: Heard, at: number): string {
  const called = code && new Intl.DisplayNames(language, { type: "language", fallback: "none" }).of(code);
  return called || title || words.sounds.one(at + 1);
}

function said({ language: code, title, channels }: Heard, at: number): string {
  const { marks, sounds } = words;
  const parts = [sounds.one(at + 1), code && title, channels === 1 ? sounds.mono : channels === 2 ? sounds.stereo : channels > 5 ? `${channels - 1}.1` : ""];
  return parts.filter(Boolean).join(marks.comma);
}

/** Which of several sound tracks is taken. */
export function SoundField({ row, desk, isDisabled, change }: { row: Row; desk: Desk; isDisabled: boolean; change: React.Dispatch<Parameters<typeof act>[1]> }) {
  const heard = row.measures?.sounds ?? [];
  // A sound is made of the first one, and a video keeps all.
  const isAlone = isSound(result(row, desk) ?? "") || canBeHeard(row, desk);
  const own = isAlone ? 0 : null;
  const at = row.sound ?? own;
  const shown = at === null ? words.sounds.all : named(heard[at]!, at);
  const all = isAlone ? [] : [{ ending: null, told: words.sounds.all }];
  return (
    <div className="line sounds">
      <span>{words.sounds.title}</span>
      <Picker
        label={`${words.sounds.title}${words.marks.colon}${shown}`} shown={shown} look={at === own ? "pick more" : "pick more chosen"} current={at === null ? null : String(at)} isChanged={false} isDisabled={isDisabled}
        choices={[...all, ...heard.map((one, place) => ({ ending: String(place), told: named(one, place), note: said(one, place) }))]}
        choose={(place) => change({ do: "sound", id: row.id, sound: place === null || Number(place) === own ? null : Number(place) })}
      />
    </div>
  );
}
