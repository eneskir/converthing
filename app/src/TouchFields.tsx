import type { Touch } from "./bridge.ts";
import { type Dots, times } from "./cut.ts";
import { Picker } from "./Picker.tsx";
import type { act, Row } from "./rows.ts";
import { words } from "./words.ts";

interface Props {
  row: Row;
  photo: Dots | null | undefined;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

const TIMES = [1, 2, 4] as const;
/** The converter makes none with more dots. */
const MOST_DOTS = 200e6;
const REMOVE = "remove";

/** Whether the background of a picture goes, and how many times as large it becomes. */
export function TouchFields({ row: { id, touch }, photo, isDisabled, change }: Props) {
  const { background, keep, remove, enlarge } = words.touch;
  const to = (next: Partial<Touch>) => change({ do: "touch", id, touch: { ...touch, ...next } });
  const isTooLarge = (many: number) => photo != null && many > 1 && times(photo, many).reduce((dots, side) => dots * side) > MOST_DOTS;
  return (
    <>
      <div className="line">
        <span>{background}</span>
        <Picker
          label={background} shown={touch.noGround ? remove : keep} look={touch.noGround ? "pick more mark" : "pick more"} current={touch.noGround ? REMOVE : null} isChanged={touch.noGround} isDisabled={isDisabled}
          choices={[{ ending: null, told: keep }, { ending: REMOVE, told: remove }]} choose={(choice) => to({ noGround: choice === REMOVE })}
        />
      </div>
      <div className="line">
        <span>{enlarge}</span>
        <div className="kinds enlarge" role="group" aria-label={enlarge} data-changed={touch.times > 1 || undefined}>
          <div className="joined">
            {TIMES.map((many) => <button key={many} type="button" aria-pressed={many === touch.times} disabled={isDisabled || isTooLarge(many)} onClick={() => to({ times: many })}>{many}×</button>)}
          </div>
        </div>
      </div>
    </>
  );
}
