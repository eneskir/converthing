import type { Desk } from "./rows.ts";

/** Which rows are chosen. A single one is the open row of the desk; `ids` holds two or more. */
export interface Choice {
  ids: number[];
  /** Where a span chosen with Shift begins. */
  anchor: number | null;
}

export const NONE: Choice = { ids: [], anchor: null };

export interface Held {
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
}

/** The choice and the row that is open after a click or a key. */
export interface Step {
  choice: Choice;
  open: number | null;
}

const idsOf = (desk: Desk) => desk.rows.map((row) => row.id);

/** The chosen rows, in the order of the list. */
export function selected(desk: Desk, choice: Choice): number[] {
  const chosen = new Set(desk.open === null ? choice.ids : [desk.open]);
  return idsOf(desk).filter((id) => chosen.has(id));
}

/** The list with the chosen rows alone, for what holds for them. */
export function part(desk: Desk, ids: number[]): Desk {
  const chosen = new Set(ids);
  return { ...desk, rows: desk.rows.filter((row) => chosen.has(row.id)) };
}

function only(desk: Desk, ids: number[], anchor: number | null): Step {
  const chosen = new Set(ids);
  const ordered = idsOf(desk).filter((id) => chosen.has(id));
  return { choice: { ids: ordered.length > 1 ? ordered : [], anchor }, open: ordered.length === 1 ? ordered[0]! : null };
}

function span(desk: Desk, from: number, to: number): number[] {
  const ids = idsOf(desk);
  const [first, last] = [ids.indexOf(from), ids.indexOf(to)].toSorted((one, other) => one - other);
  return ids.slice(first, last! + 1);
}

/** The anchor, or what stands in for it when its row is gone. */
function start(desk: Desk, choice: Choice, fallback: number): number {
  const ids = idsOf(desk);
  return choice.anchor !== null && ids.includes(choice.anchor) ? choice.anchor : (selected(desk, choice)[0] ?? fallback);
}

export function click(desk: Desk, choice: Choice, id: number, held: Held): Step {
  const now = selected(desk, choice);
  const adds = held.ctrlKey || held.metaKey;
  if (held.shiftKey) {
    const from = start(desk, choice, id);
    return only(desk, [...(adds ? now : []), ...span(desk, from, id)], from);
  }
  if (adds) return only(desk, now.includes(id) ? now.filter((one) => one !== id) : [...now, id], id);
  return only(desk, [id], id);
}

/** What a key does in the whole list, or null when it is not one of its keys. */
export function listKey(desk: Desk, choice: Choice, key: string, held: Held): Step | null {
  const adds = held.ctrlKey || held.metaKey;
  if (held.altKey) return null;
  if (adds && key.toLowerCase() === "a") return only(desk, idsOf(desk), start(desk, choice, desk.rows[0]!.id));
  if (key === "Escape" && selected(desk, choice).length > 0) return only(desk, [], choice.anchor);
  return null;
}

/** What a key does at the row `at`: where the keyboard goes, and the choice when it changes. */
export function rowKey(desk: Desk, choice: Choice, at: number, key: string, held: Held): { to: number; step: Step | null } | null {
  const adds = held.ctrlKey || held.metaKey;
  if (held.altKey) return null;
  if (key === " " && adds) return { to: at, step: click(desk, choice, at, { ctrlKey: true }) };
  const by = { ArrowDown: 1, ArrowUp: -1 }[key];
  if (by === undefined) return null;
  const to = idsOf(desk)[idsOf(desk).indexOf(at) + by];
  if (to === undefined) return null;
  if (held.shiftKey) return { to, step: click(desk, { ...choice, anchor: start(desk, choice, at) }, to, held) };
  return { to, step: adds ? null : click(desk, choice, to, {}) };
}

/** After rows left the list or one was opened elsewhere: null when nothing has to change. */
export function settle(desk: Desk, choice: Choice): Step | null {
  if (choice.ids.length === 0) return null;
  const left = idsOf(desk).filter((id) => choice.ids.includes(id));
  if (desk.open !== null) return { choice: { ...choice, ids: [] }, open: desk.open };
  if (left.length === choice.ids.length) return null;
  return only(desk, left, choice.anchor);
}
