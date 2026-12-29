import { memo } from "react";

import { Endings, kept } from "./Endings.tsx";
import { Glyph } from "./Glyph.tsx";
import { Icon } from "./Icon.tsx";
import { lastPart } from "./path.ts";
import { summary } from "./Losses.tsx";
import { type act, canBecome, type Desk, endings, isHopeless, lacksPassword, result, results, type Row, willChange, wrongEnding } from "./rows.ts";
import type { Held } from "./selection.ts";
import { duration, ending, FOLDER, size, words } from "./words.ts";

interface Props {
  row: Row;
  desk: Desk;
  isChosen: boolean;
  /** A click on the row; the held keys say how it chooses. */
  pick: (id: number, held: Held) => void;
  /** The rows that can get the same endings. */
  others: (row: Row) => number[];
  tabIndex: number;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  reveal: (paths: string[]) => Promise<void>;
}

/** Takes a row off the list; the keyboard goes on to the one beside it. */
function takeOff(event: React.SyntheticEvent, remove: () => void) {
  const row = event.currentTarget.closest("li")!;
  const button = (event.target as HTMLElement).matches(".remove") ? ".remove" : ".open";
  (row.nextElementSibling ?? row.previousElementSibling)?.querySelector<HTMLElement>(button)?.focus();
  remove();
}

/** Whether both look the same. Whatever else of the desk a row needs is asked for when somebody clicks. */
const isSame = (one: Props, other: Props) =>
  one.row === other.row && one.isChosen === other.isChosen && one.tabIndex === other.tabIndex
  && one.pick === other.pick && one.others === other.others && one.change === other.change && one.reveal === other.reveal
  && one.desk.allUnder === other.desk.allUnder && (one.desk.underWay === null) === (other.desk.underWay === null)
  && (one.desk.open === one.row.id) === (other.desk.open === other.row.id) && result(one.row, one.desk) === result(other.row, other.desk);

export const FileRow = memo(function FileRow({ row, desk, isChosen, pick, others, tabIndex, change, reveal }: Props) {
  const { file, state } = row;
  const whole = file.ending ? `${file.name}.${file.ending}` : file.name;
  const to = result(row, desk);
  const own = file.what?.ending ?? file.ending;
  const wrong = wrongEnding(row);
  const isChanged = willChange(row, desk);
  const isBusy = desk.underWay !== null;
  const isFolder = state.is === "done" && to === FOLDER;
  const made = results(row).map(lastPart);
  // A result gets another name when its own was taken.
  const called = isFolder ? made[0]! : made.length === 1 && made[0]!.endsWith(`.${to}`) ? made[0]!.slice(0, -1 - to!.length) : file.name;
  const remove = () => change({ do: "remove", id: row.id });
  return (
    <li
      className="row" data-id={row.id} data-open={isChosen || undefined} aria-current={isChosen || undefined} data-idle={!canBecome(row) || undefined}
      onClick={(event) => {
        if ((event.target as HTMLElement).closest("button, .endings")) return;
        // The arrows go on from the row that was clicked.
        event.currentTarget.querySelector<HTMLElement>(".open")?.focus({ preventScroll: true });
        pick(row.id, event);
      }}
      onKeyDown={(event) => { if (event.key === "Delete" && state.is !== "working") takeOff(event, remove); }}
    >
      <button type="button" className="open" tabIndex={tabIndex} aria-label={words.large(whole)} aria-expanded={desk.open === row.id} title={words.large(whole)} onClick={(event) => pick(row.id, event)}>
        {row.picture ? <img className="picture" src={row.picture} alt="" /> : <Glyph family={file.what?.family ?? null} />}
      </button>
      <div className="what">
        <div className="name">
          <span className="stem" title={whole}>{called}</span>{!isFolder && "."}
          <span className="pair">
            {isChanged && (wrong !== null || to !== own) && <s className={wrong !== null ? "wrong ending" : "ending"}>{wrong ?? (file.ending || own)}</s>}
            {state.is === "done"
              ? <span className="ending">{!isFolder && to}</span>
              : <Endings name={whole} current={isHopeless(row) ? own : (to ?? own)} wrong={wrong} own={kept(row, desk)} isChanged={isChanged} tabIndex={tabIndex} isDisabled={isBusy} endings={endings(row, desk)} kind={own} family={file.what?.family ?? null} others={() => others(row)} choose={(ending, more) => change({ do: "end", ids: [row.id, ...more], to: ending })} />}
          </span>
        </div>
        <Below row={row} desk={desk} isFolder={isFolder} tabIndex={tabIndex} open={() => pick(row.id, {})} />
      </div>
      <Weight row={row} name={whole} />
      {state.is === "done"
        ? <button type="button" className="square reveal" tabIndex={tabIndex} aria-label={words.shown} title={words.shown} onClick={() => void reveal(results(row))}><Icon shape="folder" /></button>
        : <span />}
      <button type="button" className="square remove" tabIndex={tabIndex} aria-label={words.remove(whole)} title={words.remove(whole)} disabled={state.is === "working"} onClick={(event) => takeOff(event, remove)}>
        <Icon shape="remove" />
      </button>
    </li>
  );
}, isSame);

/** The line under the name: what went wrong, what changed, or else what the file is. */
function Below({ row, desk, isFolder, tabIndex, open }: { row: Row; desk: Desk; isFolder: boolean; tabIndex: number; open: () => void }) {
  const { file, measures, state } = row;
  if (state.is === "failed") return <small className="failed" title={state.why.detail}>{words.why[state.why.word]}</small>;
  if (state.is === "done" && state.losses.length > 0) {
    const { changed, told } = summary(state.losses);
    return <small className="told">{changed > 0 && <Icon shape="warn" />}<button type="button" className={changed > 0 ? "link changed" : "link"} tabIndex={tabIndex} title={told} onClick={open}>{told}</button></small>;
  }
  const facts = file.what
    ? [
        isFolder ? words.asFolder : null,
        file.what.isNamedRight ? null : words.really(ending(file.what.ending)),
        measures?.size?.join(" × "),
        measures?.seconds ? duration(measures.seconds) : null,
        canBecome(row) ? null : words.empty,
        row.password !== null && state.is !== "done" ? words.isLocked : null,
        lacksPassword(row, desk) ? words.noPassword : null,
      ]
    : [words.unknown];
  return <small>{facts.filter(Boolean).join(words.marks.comma)}</small>;
}

function Weight({ row: { file, state, under }, name }: { row: Row; name: string }) {
  const own = size(file.bytes);
  if (state.is === "working") return <progress max={1} value={state.done} aria-label={name} />;
  if (state.is === "done") return <span className="weight">{state.bytes !== file.bytes && <><s>{own}</s> </>}<b>{size(state.bytes)}</b></span>;
  if (under === null) return <span className="weight">{own}</span>;
  return <span className="weight"><span className="pair">{under < file.bytes && <s>{own}</s>} <span className="mark">{under < file.bytes ? size(under) : words.under(size(under))}</span></span></span>;
}
