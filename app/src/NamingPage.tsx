import { useRef } from "react";

import { Glyph } from "./Glyph.tsx";
import "./folders.css";
import { Icon } from "./Icon.tsx";
import { nameOf as oldName } from "./many.ts";
import { allowed, nameOf, type Naming, type NamingAct, type Proposal, renames } from "./naming.ts";
import type { Row } from "./rows.ts";
import { Slide } from "./Slide.tsx";
import { words } from "./words.ts";

interface Props {
  rows: Row[];
  naming: Naming;
  /** How many files are still to be read. */
  unread: number;
  change: React.Dispatch<NamingAct>;
  choose: () => void;
  rename: () => void;
  back: () => void;
}

/** A letter from a firm tells more than one thing, and all of them are in its name. */
const WHOLE_BILL = 3;
const from = ({ source, texts }: Proposal): string => (source === "bill" && texts.length < WHOLE_BILL ? words.naming.from.partOfBill : words.naming.from[source]);

/** The files with the names that were found in them. Nothing is renamed before the button is pressed. */
export function NamingPage({ rows, naming, unread, change, choose, rename, back }: Props) {
  const list = useRef<HTMLUListElement>(null);
  const { title, count, reading, click, stays, go } = words.naming;
  const files = rows.map(({ file }) => file);
  const next = renames(files, naming).length;
  const isBusy = naming.isWorking;
  const read = files.find(({ path }) => !(path in naming.found))?.path;
  return (
    <main className="files">
      <div className="left">
        <div className="sheet">
          <ul ref={list} className="rows" aria-label={title}>{rows.map((row) => <Line key={row.id} row={row} isRead={row.file.path === read} naming={naming} change={change} />)}</ul>
        </div>
        <div className="under"><button type="button" className="act" disabled={isBusy} onClick={choose}><Icon shape="plus" />{words.add}</button></div>
        <Slide of={list} />
      </div>
      <aside className="side" aria-label={title}>
        <div className="says">
          <button type="button" className="act" disabled={isBusy} onClick={back}><Icon shape="back" />{words.hiding.back}</button>
          <h1>{title}</h1>
          <p className="soft" role="status">{unread > 0 ? reading(rows.length - unread, rows.length) : count(next, rows.length)}</p>
          <p className="note">{click}</p>
          <p className="note">{stays}</p>
        </div>
        <div className="out">
          {unread > 0 && <progress max={rows.length} value={rows.length - unread} aria-label={title} />}
          <button type="button" className="go" disabled={isBusy || unread > 0 || next === 0} onClick={(event) => { if (event.detail < 2) rename(); }}>{go(next)}</button>
        </div>
      </aside>
    </main>
  );
}

function Line({ row, isRead, naming, change }: { row: Row; isRead: boolean; naming: Naming; change: Props["change"] }) {
  const { file, picture } = row;
  const { path } = file;
  const old = oldName(row);
  const { stem, ending, isNew } = nameOf(file, naming);
  const found = naming.found[path];
  const failed = naming.failed[path];
  const { was, none, same, of, looking, unnamed } = words.naming;
  const isTyped = naming.typed[path] !== undefined;
  return (
    <li className="row named">
      {picture ? <img className="picture" src={picture} alt="" /> : <Glyph family={file.what?.family ?? null} />}
      <div className="what">
        <label className={isNew ? "new-name mark" : "new-name"} title={old}>
          <input
            value={stem} spellCheck={false} maxLength={120} disabled={naming.isWorking} aria-label={of(old)}
            onChange={(event) => change({ do: "type", path, text: allowed(event.target.value) })} onBlur={() => change({ do: "leave", path })}
            onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }}
          />
          {ending && <span>.{ending}</span>}
        </label>
        {failed ? <small className="failed" role="alert" title={failed}>{unnamed}</small> : <small>{isNew ? was(old) : found === undefined ? isRead && looking : found === null ? none : same}</small>}
      </div>
      <span className="from">{isNew && found && !isTyped && from(found)}</span>
      <button type="button" className="square remove" aria-label={words.remove(old)} title={words.remove(old)} disabled={naming.isWorking} onClick={() => change({ do: "takeOff", path })}><Icon shape="remove" /></button>
    </li>
  );
}
