import type { Bridge } from "./bridge.ts";
import { useHasWrong } from "./drafts.ts";
import { Icon } from "./Icon.tsx";
import { type act, type Desk, isDrawn, ready, results as resultsOf, type Row } from "./rows.ts";
import { SaveIn } from "./SaveIn.tsx";
import { words } from "./words.ts";

/** What a button says and does. */
interface Deed {
  says: string;
  go: () => void;
  isOff: boolean;
}

interface Props {
  bridge: Bridge;
  desk: Desk;
  /** All rows of the list, also when the buttons are for some of them: the way counts all that are under way. */
  every: Row[];
  /** The one that is open among others. The main button is for it alone then, and another one for all. */
  one: Row | undefined;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  /** Not yet: somebody should first see what is cut off, or the rules of a form are still being read. */
  isHeld: boolean;
  convert: (rows: Row[]) => void;
}

/** Where the results go, how far they are, and what begins it. */
export function Go({ bridge, desk, every, one, change, isHeld: isWaiting, convert }: Props) {
  const hasWrong = useHasWrong();
  const isHeld = isWaiting || hasWrong;
  const { rows, underWay } = desk;
  const next = ready(desk);
  const results = rows.flatMap(resultsOf);
  const shown = words.shownAll(results.length);
  const reveal = () => void bridge.reveal(results);
  const areFailed = next.length > 0 && next.every((row) => row.state.is === "failed");
  const [first] = next;
  const deed = (row: Row): Deed => {
    const made = resultsOf(row);
    if (made.length > 0) return { says: words.shownAll(made.length), go: () => void bridge.reveal(made), isOff: false };
    if (!next.includes(row)) return { says: words.convertThis, go: () => undefined, isOff: true };
    const says = row.state.is === "failed" ? words.again : isDrawn(row, desk) ? words.saveLooks(row.looks) : words.convertThis;
    return { says, go: () => convert([row]), isOff: isHeld };
  };
  const single = first && isDrawn(first, desk) ? words.saveLooks(first.looks) : words.anyChange;
  const beginAll = rows.length === 1 ? (areFailed ? words.again : single) : next.length === 0 ? words.anyChange : areFailed ? words.againAll(next.length) : words.convert(next.length);
  const begun = every.filter((row) => underWay?.includes(row.id));
  const done = begun.reduce((sum, { state }) => sum + (state.is === "working" ? state.done : 1), 0);
  const all: Deed = next.length === 0 && results.length > 0 ? { says: shown, go: reveal, isOff: false } : { says: beginAll, go: () => convert(next), isOff: next.length === 0 || isHeld };
  const main = one ? deed(one) : all;
  const hasMore = one !== undefined && (next.some((row) => row !== one) || (next.length === 0 && results.length > resultsOf(one).length));
  return (
    <div className="out">
      {underWay && (
        <div className="way">
          <span>{words.ofAll(begun.filter(({ state }) => state.is !== "working").length, underWay.length)}</span>
          <progress max={underWay.length} value={done} aria-label={words.files(underWay.length)} />
        </div>
      )}
      {!underWay && next.length > 0 && results.length > 0 && !one && <button type="button" className="act" onClick={reveal}><Icon shape="folder" />{shown}</button>}
      {!underWay && next.length > 0 && <SaveIn bridge={bridge} desk={desk} change={change} />}
      {!underWay && hasMore && <button type="button" className="box all" disabled={all.isOff} onClick={all.go}>{all.says}</button>}
      {/* One button all the way, so that the keyboard stays on it. The second click of a double one must not stop what the first began. */}
      <button type="button" className="go" disabled={!underWay && main.isOff} onClick={(event) => { if (event.detail < 2) underWay ? void bridge.stop() : main.go(); }}>
        {underWay ? words.stop : main.says}
      </button>
    </div>
  );
}
