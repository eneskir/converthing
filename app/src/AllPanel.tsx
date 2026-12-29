import type { Bridge } from "./bridge.ts";
import { ChosenLimit } from "./ChosenLimit.tsx";
import { purpose } from "./Endings.tsx";
import { Icon } from "./Icon.tsx";
import { LimitField } from "./LimitField.tsx";
import { summary } from "./Losses.tsx";
import { lastPart } from "./path.ts";
import { Picker } from "./Picker.tsx";
import { type act, canBeBound, canBeCleaned, canBeFitted, canBeShown, canTell, type Desk, type Group, groups, lacksPassword, ready, result, type Row } from "./rows.ts";
import { Traces } from "./Traces.tsx";
import { plain, size, words } from "./words.ts";

type Change = React.Dispatch<Parameters<typeof act>[1]>;

/** What holds for all files, and at the end how it went. */
export function AllPanel({ bridge, desk, isPart, change, toPages, toSlides, toNames }: { bridge: Bridge; desk: Desk; isPart: boolean; change: Change; toPages: () => void; toSlides: () => void; toNames: () => void }) {
  const { rows, allUnder, underWay } = desk;
  const isBusy = underWay !== null;
  const count = (is: Row["state"]["is"]) => rows.filter((row) => row.state.is === is).length;
  const [done, failed] = [count("done"), count("failed")];
  const isOver = !isBusy && done + failed > 0;
  const before = rows.reduce((sum, { file }) => sum + file.bytes, 0);
  const now = rows.reduce((sum, { file, state }) => sum + (state.is === "done" ? state.bytes : file.bytes), 0);
  const kinds = groups(desk);
  const telling = rows.filter((row) => row.state.is !== "done" && canTell(row));
  const stuck = telling.find((row) => row.untold.length > 0 && !canBeCleaned(row, desk));
  const withPages = rows.filter(canBeBound).length;
  const pictures = rows.filter(canBeShown).length;
  const next = ready(desk);
  const waiting = next.length;
  const shut = rows.filter((row) => lacksPassword(row, desk)).length;
  const rest = rows.filter((row) => row.state.is === "waiting" && !next.includes(row)).length - shut;
  const below = isBusy ? null : waiting === 0 && !isOver && kinds.length > 0 && shut === 0 ? words.pickFirst : rest > 0 && (waiting > 0 || isOver) ? words.stay(rest) : null;
  return (
    <div className="says">
      <h1 role="status">{isOver ? <>{failed === 0 && <Icon shape="ok" />}{words.outcome(done, failed)}</> : `${(isPart ? words.filesChosen : words.files)(rows.length)}${words.marks.comma}${size(before)}`}</h1>
      {isOver && done > 0 && <p className="soft">{words.instead(size(now), size(before))}</p>}
      {below && <p className="soft">{below}</p>}
      {!isBusy && !isOver && shut > 0 && <p className="soft">{words.lacking(shut)}</p>}
      {isOver && <ToCheck desk={desk} change={change} />}
      {kinds.length > 0 && (
        <section>
          <h2>{words.makeIt}</h2>
          {kinds.map((group) => <Kind key={group.family} group={group} isBusy={isBusy} change={change} />)}
        </section>
      )}
      {isPart && <ChosenLimit desk={desk} change={change} />}
      {!isPart && rows.some(({ file }) => file.what && canBeFitted(file.what)) && (
        <section className="line">
          <span>{words.allUnder}</span>
          <LimitField label={words.allUnder} under={allUnder} isDisabled={isBusy} change={(under) => change({ do: "limitAll", under })} />
        </section>
      )}
      {telling.length > 0 && <section><Traces bridge={bridge} rows={telling} isWanted={desk.wantsTraces} stuck={stuck && (result(stuck, desk) ?? undefined)} isDisabled={isBusy} change={change} /></section>}
      {withPages > 1 && (
        <section className="line">
          <span id="one-pdf">{words.allInOne(withPages, !isPart && withPages === rows.length)}</span>
          <button type="button" className="box" aria-describedby="one-pdf" disabled={isBusy} onClick={toPages}>{words.bind}</button>
        </section>
      )}
      {pictures > 1 && (
        <section className="line">
          <span id="one-video">{words.slides.all(pictures, !isPart && pictures === rows.length)}</span>
          <button type="button" className="box" aria-describedby="one-video" disabled={isBusy} onClick={toSlides}>{words.bind}</button>
        </section>
      )}
      <section className="line">
        <span id="names">{words.naming.title}</span>
        <button type="button" className="box" aria-describedby="names" disabled={isBusy} onClick={toNames}>{words.naming.suggest}</button>
      </section>
    </div>
  );
}

function Kind({ group: { family, rows, endings, chosen, fits }, isBusy, change }: { group: Group; isBusy: boolean; change: Change }) {
  const told = words.kinds[family](rows.length);
  const shown = chosen === undefined ? words.mixed : chosen === null ? words.keep : plain(chosen);
  const choose = (to: string | null) => change({ do: "end", ids: fits(to), to });
  return (
    <div className="kind">
      <Icon shape={family} />
      <span>{told}</span>
      <Picker
        label={`${told}${words.marks.colon}${shown}`} shown={shown} look={chosen ? "pick mark" : "pick"} current={chosen} isChanged={Boolean(chosen)} isDisabled={isBusy}
        choices={[{ ending: null, told: words.keep }, ...endings.map((ending) => ({ ending, told: plain(ending), note: purpose(ending, family) }))]} choose={choose}
      />
    </div>
  );
}

/** The results somebody should look at, and the files without one. */
function ToCheck({ desk, change }: { desk: Desk; change: Change }) {
  const found = desk.rows.flatMap((row) => {
    const { file, state } = row;
    const whole = file.ending ? `${file.name}.${file.ending}` : file.name;
    if (lacksPassword(row, desk)) return [{ id: row.id, name: whole, why: words.noPassword, isBad: false }];
    if (state.is === "failed") return [{ id: row.id, name: whole, why: words.why[state.why.word], isBad: true }];
    if (state.is !== "done") return [];
    const { changed, told } = summary(state.losses);
    return changed > 0 ? [{ id: row.id, name: lastPart(state.output), why: told, isBad: false }] : [];
  });
  if (found.length === 0) return null;
  return (
    <section className="check">
      <h2>{words.check}</h2>
      <ul>
        {found.sort((one, other) => Number(other.isBad) - Number(one.isBad)).map(({ id, name, why, isBad }) => (
          <li key={id}><button type="button" onClick={() => change({ do: "open", id })}><Icon shape="warn" /><span><b>{name}</b><small className={isBad ? "failed" : undefined}>{why}</small></span></button></li>
        ))}
      </ul>
    </section>
  );
}
