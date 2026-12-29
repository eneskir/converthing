import { useEffect, useId } from "react";

import type { Bridge } from "./bridge.ts";
import { useHasWrong } from "./drafts.ts";
import { Icon } from "./Icon.tsx";
import { byFile, type Item, type Many, type ManyAct, nameOf } from "./many.ts";
import { lastPart } from "./path.ts";
import type { act, Desk } from "./rows.ts";
import { SaveIn } from "./SaveIn.tsx";
import { Slide } from "./Slide.tsx";
import { said, size, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  desk: Desk;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  many: Many<Item>;
  changeMany: React.Dispatch<ManyAct>;
  title: string;
  /** What it is made of. */
  facts: string;
  /** Of the file that is made. */
  ending: string;
  /** What the button says that makes it. */
  makes: string;
  /** Whether what is in a file is still being counted. */
  isReading?: boolean;
  list: React.RefObject<HTMLUListElement | null>;
  grid: React.ReactNode;
  /** How many are chosen. */
  chosen: string;
  /** What can be done with the chosen ones, beside taking them out. */
  forChosen: React.ReactNode;
  /** What can be wished for the whole file. */
  children: React.ReactNode;
  choose: () => void;
  make: () => void;
  back: () => void;
}

/** What Windows lets no name have. */
const FORBIDDEN = /[\\/:*?"<>|\u0000-\u001f]/g;

/** On the left all that goes into one file, in the order it will have there, and on the right that file. */
export function OneFile(props: Props) {
  const { many, changeMany, title, list, grid, chosen, forChosen, choose } = props;
  const isBusy = many.state.is === "working";

  useEffect(() => {
    const undo = (event: KeyboardEvent) => {
      if (!event.ctrlKey || event.shiftKey || event.key.toLowerCase() !== "z" || (event.target as HTMLElement).matches("input")) return;
      event.preventDefault();
      changeMany({ do: "undo" });
    };
    addEventListener("keydown", undo);
    return () => removeEventListener("keydown", undo);
  }, [changeMany]);

  return (
    <main className="files">
      <div className="left">
        <div className="sheet">{grid}</div>
        <div className="under">
          <button type="button" className="act" disabled={isBusy} onClick={choose}><Icon shape="plus" />{words.add}</button>
          {many.chosen.length > 0 && !isBusy && (
            <div className="for-chosen">
              <span className="soft" role="status">{chosen}</span>
              {forChosen}
              <button type="button" className="act" onClick={() => changeMany({ do: "remove" })}>{words.takeOff}</button>
            </div>
          )}
        </div>
        <Slide of={list} />
      </div>
      <aside className="side" aria-label={title}>
        <Says {...props} />
        <Out {...props} />
      </aside>
    </main>
  );
}

function Says({ desk: { rows }, many, changeMany, title, facts, ending, isReading, children, back }: Props) {
  const { leaves, refused, state } = many;
  const isBusy = state.is === "working";
  const field = useId();
  const first = rows.find(({ id }) => id === leaves[0]?.row);
  const guilty = state.is === "failed" ? rows.find(({ id }) => id === many.guilty) : undefined;
  return (
    <div className="says">
      <button type="button" className="act" disabled={isBusy} onClick={back}><Icon shape="back" />{words.toList}</button>
      <h1>{title}</h1>
      <p className="soft" role="status">{facts}{isReading && " …"}</p>
      {state.is === "failed" && (
        <p className="made failed" role="alert" title={state.why.detail}>
          {guilty && `${nameOf(guilty)}${words.marks.colon}`}{words.why[state.why.word]}{state.why.bytes !== null && `${words.marks.stop}${words.needs(size(state.why.bytes))}`}
        </p>
      )}
      {state.is === "done" && (
        <div className="made">
          <p role="status"><Icon shape="ok" /><b>{lastPart(state.output)}</b><span className="weight">{size(state.bytes)}</span></p>
          {byFile(state.losses).map(([file, whats]) => (
            <p key={file} className="losses">{file !== "" && <><b>{file}</b><br /></>}{whats.map(said).join(words.marks.semicolon)}</p>
          ))}
        </div>
      )}
      <h2><label htmlFor={field}>{words.pdfName}</label></h2>
      <label className="field">
        <input
          id={field} spellCheck={false} maxLength={200} disabled={isBusy} value={many.name ?? first?.file.name ?? ""}
          onChange={(event) => changeMany({ do: "name", name: event.target.value.replace(FORBIDDEN, "") })}
          onBlur={() => { if (many.name?.trim() === "") changeMany({ do: "name", name: null }); }}
        />
        <span>.{ending}</span>
      </label>
      {children}
      {refused.length > 0 && (
        <section className="check">
          <h2>{words.leftOut}</h2>
          <ul>
            {refused.map(({ row, why }) => {
              const file = rows.find(({ id }) => id === row);
              return file && <li key={row}><Icon shape="warn" /><span title={why.detail}><b>{nameOf(file)}</b><small className="failed">{words.why[why.word]}</small></span></li>;
            })}
          </ul>
        </section>
      )}
    </div>
  );
}

function Out({ bridge, desk, change, many: { leaves, state }, title, makes, isReading, make }: Props) {
  const isHeld = useHasWrong() || isReading || leaves.length === 0;
  // One button all the way, so that the keyboard stays on it. The second click of a double one must not stop what the first began.
  const go = state.is === "working" ? () => void bridge.stop() : state.is === "done" ? () => void bridge.reveal([state.output]) : make;
  return (
    <div className="out">
      {state.is === "working" && <div className="way alone"><progress max={1} value={state.done} aria-label={title} /></div>}
      {(state.is === "waiting" || state.is === "failed") && <SaveIn bridge={bridge} desk={desk} change={change} />}
      <button type="button" className="go" disabled={state.is !== "working" && isHeld} onClick={(event) => { if (event.detail < 2) go(); }}>
        {state.is === "working" ? words.stop : state.is === "done" ? words.shown : makes}
      </button>
    </div>
  );
}
