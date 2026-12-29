import { useEffect, useId, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import type { act, Row } from "./rows.ts";
import { dated, type Line, lines, mayBeMarked, toldBy, type Trace, TRACE_GROUPS } from "./traces.ts";
import "./traces.css";
import { nameOf } from "./many.ts";
import { ending, language, said, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  /** The files that can tell something. */
  rows: Row[];
  /** The kind of a result in which nothing can be taken out, if there is one. */
  stuck?: string;
  /** Whether the list opens by itself, once there is something in it. */
  isWanted: boolean;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

/** Asks what the files tell, one after the other. */
export function useTold(bridge: Bridge, rows: Row[], isWanted: boolean, change: Props["change"]) {
  const next = isWanted ? rows.find((row) => row.told === null) : undefined;
  useEffect(() => {
    if (!next) return;
    void bridge.traces(next.file.path).catch(() => "unread" as const).then((told) => change({ do: "told", id: next.id, told }));
  }, [bridge, next?.id]);
}

/** What the files tell beside what they show. Each can be taken out by itself, and none is until somebody marks it. */
export function Traces({ bridge, rows, stuck, isWanted, isDisabled, change }: Props) {
  const id = useId();
  // Many files are read only once somebody wants to know.
  const [isOpen, setOpen] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  // Work that was begun with the keyboard leaves the list open over the picture.
  useEffect(() => { if (isDisabled) list.current!.hidePopover(); }, [isDisabled]);
  const isOne = rows.length === 1;
  useTold(bridge, rows, isOne || isOpen, change);
  const known = rows.filter((row) => row.told !== null).length;
  const isKnown = known === rows.length;
  const found = lines(rows);
  const out = found.filter((line) => line.isOut);
  const canOpen = !isDisabled && (isKnown ? found.length > 0 : !isOne);
  useEffect(() => {
    if (!isWanted) return;
    if (canOpen) list.current!.showPopover();
    if (canOpen || isKnown) change({ do: "sawTraces" });
  }, [isWanted, canOpen, isKnown]);
  const { title, none, unread, look, gone, went, all, noneOfThem, groups, stays, accepted, refused, accept, refuse, needsEditing, cannot, unseen } = words.traces;
  const isDone = rows.every((row) => row.state.is === "done");
  const dark = rows.filter((row) => row.told === "unread");
  const nothing = dark.length > 0 ? unread : none;
  const shown = !isKnown ? (isOne ? "…" : look) : found.length === 0 ? nothing : out.length > 0 ? (isDone ? went : gone)(out.length) : look;
  const mark = (traces: Trace[], isOut: boolean) => change({ do: "untold", ids: rows.map((row) => row.id), traces, isOut });
  // Only for Word can the text be brought back to what it was.
  const canRefuse = rows.every((row) => row.file.what?.ending === "docx" || !toldBy(row).some((told) => told.trace === "changes"));
  const settled = rows.filter((row) => toldBy(row).some((told) => told.trace === "changes")).map((row) => canRefuse && row.refusesChanges);
  /** Null while the files differ. */
  const refuses = settled.every((way) => way === settled[0]) ? settled[0] === true : null;
  const isKept = (trace: Trace) => found.some((line) => line.trace === trace && !line.isOut);
  return (
    <div className="line">
      <span>{title}</span>
      <button
        type="button" className={out.length > 0 && !isDone ? "box mark" : "box"} disabled={isDisabled || (isOne || isKnown) && found.length === 0} aria-label={`${title}${words.marks.colon}${shown}`}
        popoverTarget={id}
      >
        {shown}
      </button>
      <div id={id} ref={list} popover="auto" className="traces" onToggle={(event) => setOpen(event.newState === "open")}>
        {!isKnown && <p role="status">{words.ofAll(known, rows.length)}</p>}
        {isKnown && TRACE_GROUPS.map((group) => {
          const own = found.filter((line) => line.group === group);
          if (own.length === 0) return null;
          const areAll = own.every((line) => line.isOut);
          return (
            <fieldset key={group}>
              <legend>{groups[group]}</legend>
              {group !== "content" && own.length > 1 && <button type="button" className="link" onClick={() => mark(own.map((line) => line.trace), !areAll)}>{areAll ? noneOfThem : all}</button>}
              {own.map((line) => <OneTrace key={line.trace} line={line} isOne={isOne} isDone={isDone} mark={(isOut) => mark([line.trace], isOut)} />)}
              {group === "making" && mayBeMarked(own) && <p>{stays}</p>}
              {group === "content" && own.some((line) => line.trace === "changes" && line.isOut) && (
                <div className="settle">
                  {canRefuse && (
                    <div className="joined" role="group" aria-label={words.traces.names.changes}>
                      {[false, true].map((way) => <button key={String(way)} type="button" className="box" aria-pressed={refuses === way} onClick={() => change({ do: "refuse", ids: rows.map((row) => row.id), refuses: way })}>{way ? refuse : accept}</button>)}
                    </div>
                  )}
                  <p>{refuses === null ? words.mixed : refuses ? refused : accepted}</p>
                </div>
              )}
              {group === "content" && out.length > 0 && isKept("editing") && <p>{needsEditing}</p>}
            </fieldset>
          );
        })}
      </div>
      {isKnown && !isOne && dark.length > 0 && <small className="failed" role="alert" title={dark.map(nameOf).join("\n")}>{unseen(dark.length)}{words.marks.colon}{dark.slice(0, 2).map(nameOf).join(words.marks.comma)}{dark.length > 2 && " …"}</small>}
      {out.length > 0 && stuck && <small className="failed" role="alert">{cannot(ending(stuck))}</small>}
    </div>
  );
}

function OneTrace({ line: { trace, value, files, isOut }, isOne, isDone, mark }: { line: Line; isOne: boolean; isDone: boolean; mark: (isOut: boolean) => void }) {
  const told = isOne ? (trace === "date" ? dated(value, language) : trace === "preview" ? said(value) : value) : words.files(files);
  return (
    <label>
      <input type="checkbox" checked={isOut} onChange={(event) => mark(event.target.checked)} />
      <b><span className={isOut && !isDone ? "mark" : undefined}>{words.traces.names[trace]}</span></b>
      <small title={told}>{told}</small>
    </label>
  );
}
