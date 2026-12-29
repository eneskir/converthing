import { useCallback, useEffect, useState } from "react";

import type { Bridge, Past, Slip } from "./bridge.ts";
import { Icon } from "./Icon.tsx";
import { Losses } from "./Losses.tsx";
import { folderOf, lastPart } from "./path.ts";
import { day, ending, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  slips: Slip[];
  /** Asks for them again. */
  loadSlips: () => void;
}

export function History({ bridge, slips, loadSlips }: Props) {
  const [past, setPast] = useState<Past[] | null>(null);
  const [failed, setFailed] = useState<Record<string, string>>({});
  const load = useCallback(() => void bridge.history().then(setPast, () => setPast([])), [bridge]);
  useEffect(() => {
    load();
    return bridge.onChanged(load);
  }, [bridge, load]);
  const undo = (id: string) => bridge.undo(id).then(load, (why: unknown) => setFailed((others) => ({ ...others, [id]: String(why) })));
  const settle = (path: string, done: Promise<void>) => done
    .then(() => setFailed(({ [path]: _, ...others }) => others))
    .catch((why: unknown) => setFailed((others) => ({ ...others, [path]: String(why) })))
    .finally(() => { load(); loadSlips(); });
  // A file that could not be converted has its old name again, so it is no slip any more.
  const lost = Object.keys(failed).filter((key) => !slips.some((slip) => slip.new === key) && !past?.some(({ id }) => id === key));
  const namesakes = (path: string) => (past ?? []).filter(({ old }) => lastPart(old).toLowerCase() === lastPart(path).toLowerCase());
  const isTwice = (path: string) => new Set(namesakes(path).map(({ old }) => folderOf(old))).size > 1;
  if (!past) return <main className="page" />;
  return (
    <main className="page">
      <h1 className="unseen">{words.history}</h1>
      {slips.length > 0 && (
        <ul className="past slips">
          {slips.map((slip) => <SlipLine key={slip.new} bridge={bridge} slip={slip} problem={failed[slip.new]} settle={settle} />)}
        </ul>
      )}
      {lost.map((path) => <p key={path} className="failed" role="alert" title={failed[path]}>{lastPart(path)}{words.marks.colon}{words.notMended}</p>)}
      <p>{past.length === 0 ? words.nothingYet : words.undoMore}</p>
      <ul className="past">
        {past.map(({ id, old, new: made, when, losses }) => (
          <li key={id}>
            <div>
              <span className="name" title={made}><s>{lastPart(old)}</s> {lastPart(made)}</span>
              <small>{day(when)}{isTwice(old) && `${words.marks.comma}${folderOf(old)}`}{failed[id] && <span className="failed" role="alert" title={failed[id]}>{words.marks.comma}{words.notUndone}</span>}</small>
              <Losses losses={losses.map((what) => ({ layer: "", what }))} />
            </div>
            <button type="button" className="act" onClick={() => void bridge.reveal([made])}><Icon shape="folder" />{words.shown}</button>
            <button type="button" className="act" aria-label={`${words.undo}${words.marks.colon}${made}`} onClick={() => void undo(id)}><Icon shape="undo" />{words.undo}</button>
          </li>
        ))}
      </ul>
    </main>
  );
}

interface LineProps {
  bridge: Bridge;
  slip: Slip;
  problem: string | undefined;
  settle: (path: string, done: Promise<void>) => Promise<void>;
}

/** A name with a slip, and the ways to put it right. */
function SlipLine({ bridge, slip, problem, settle }: LineProps) {
  const [isBusy, setBusy] = useState(false);
  const [name, wrong] = [lastPart(slip.new).replace(/[^.]*$/, ""), slip.new.split(".").at(-1)!];
  const act = (done: Promise<void>) => {
    setBusy(true);
    void settle(slip.new, done).then(() => setBusy(false));
  };
  return (
    <li>
      <div>
        <span className="name" title={slip.new}><s>{lastPart(slip.old)}</s> {name}<span className="wrong">{wrong}</span></span>
        <small>{words.noSuchEnding(wrong)}{words.marks.comma}{day(slip.when)}{problem && <span className="failed" role="alert" title={problem}>{words.marks.comma}{words.notMended}</span>}</small>
      </div>
      <div className="choices">
        <div className="joined">
          {slip.meant.map((meant) => (
            <button key={meant} type="button" className="box" disabled={isBusy} onClick={() => act(bridge.mend(slip.new, meant))}>{words.changeTo(ending(meant))}</button>
          ))}
        </div>
        <button type="button" className="act" disabled={isBusy} onClick={() => act(bridge.mend(slip.new, null))}>{words.oldName}</button>
        <button type="button" className="act" disabled={isBusy} onClick={() => act(bridge.leave(slip.new))}>{words.leaveName}</button>
      </div>
    </li>
  );
}
