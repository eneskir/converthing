import { useCallback, useEffect, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import { FileRow } from "./FileRow.tsx";
import { type act, alike, type Desk, type Row } from "./rows.ts";
import { type Choice, click, type Held, listKey, NONE, rowKey, selected, type Step } from "./selection.ts";
import "./several.css";
import { words } from "./words.ts";

interface Props {
  list: React.RefObject<HTMLUListElement | null>;
  bridge: Bridge;
  desk: Desk;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  choice: Choice;
  take: (step: Step) => void;
  /** Takes the chosen rows off. */
  takeOff: () => void;
  /** The row that was open before this list came. */
  from: number | null;
}

/** The files. With the keyboard, Tab goes through one row and on; the arrows go from row to row. */
export function List({ list, bridge, desk, change, choice, take, takeOff, from }: Props) {
  const last = useRef(from);
  const [active, setActive] = useState(from);
  const current = desk.rows.some((row) => row.id === active) ? active : desk.rows[0]!.id;

  useEffect(() => {
    const row = list.current?.querySelector(`[data-id="${desk.open ?? last.current}"]`);
    if (desk.open !== null) row?.scrollIntoView({ block: "nearest" });
    // What closed it is gone, and the keyboard with it.
    else if (document.activeElement === document.body) row?.querySelector<HTMLElement>(".open")?.focus();
    last.current = desk.open;
  }, [desk.open]);

  // A row that looks as before is not drawn again, so what it calls must know the newest state by itself.
  const newest = useRef({ desk, choice, take });
  newest.current = { desk, choice, take };
  const pick = useCallback((id: number, held: Held) => newest.current.take(click(newest.current.desk, newest.current.choice, id, held)), []);
  const others = useCallback((row: Row) => alike(row, newest.current.desk), []);

  const chosen = new Set(selected(desk, choice));
  const rowOf = (target: EventTarget) => Number((target as HTMLElement).closest<HTMLElement>("li.row")?.dataset.id);

  // Ctrl+A and Escape hold wherever the keyboard is, except where text is written or endings are open.
  useEffect(() => {
    const press = (event: KeyboardEvent) => {
      if (event.defaultPrevented || (event.target as HTMLElement).closest?.("input, textarea, [popover]")) return;
      const step = listKey(desk, choice, event.key, event);
      if (!step) return;
      event.preventDefault();
      take(step);
    };
    addEventListener("keydown", press);
    return () => removeEventListener("keydown", press);
  });

  const press = (event: React.KeyboardEvent) => {
    if (event.defaultPrevented) return;
    const at = rowOf(event.target);
    const found = at ? rowKey(desk, choice, at, event.key, event) : null;
    if (!found) return;
    event.preventDefault();
    const next = list.current!.querySelector(`[data-id="${found.to}"]`)!;
    const kind = ["button.ending", ".reveal", ".remove"].find((one) => (event.target as HTMLElement).matches(one)) ?? ".open";
    (next.querySelector<HTMLElement>(`:is(${kind}):enabled`) ?? next.querySelector<HTMLElement>(".open"))?.focus();
    if (found.step) take(found.step);
  };

  /** Delete on one of several chosen rows takes them all off. */
  const erase = (event: React.KeyboardEvent) => {
    if (event.key !== "Delete" || chosen.size < 2 || !chosen.has(rowOf(event.target))) return;
    event.preventDefault();
    event.stopPropagation();
    takeOff();
  };

  return (
    <ul
      ref={list} className="rows" data-several={chosen.size > 1 || undefined} aria-label={words.files(desk.rows.length)} onKeyDown={press} onKeyDownCapture={erase}
      onFocus={(event) => setActive(rowOf(event.target))}
      // Choosing with a held key must not mark the text.
      onMouseDown={(event) => { if (event.shiftKey || event.ctrlKey || event.metaKey) event.preventDefault(); }}
      onClick={(event) => { if (event.target === event.currentTarget) take({ choice: NONE, open: null }); }}
    >
      {desk.rows.map((row) => <FileRow key={row.id} row={row} desk={desk} isChosen={chosen.has(row.id)} pick={pick} others={others} tabIndex={row.id === current ? 0 : -1} change={change} reveal={bridge.reveal} />)}
    </ul>
  );
}
