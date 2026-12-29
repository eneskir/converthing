import { useLayoutEffect, useRef, useState } from "react";

import { type Item, type Many, type ManyAct, nameOf, slot } from "./many.ts";
import type { Row } from "./rows.ts";
import type { Seen } from "./usePictures.ts";

/** What is seen and said of a leaf. */
export interface Told {
  /** The name of the picture it is to be shown with. */
  wanted: string;
  picture: Seen | null | undefined;
  /** The shape of its place until the picture is there. */
  ratio: number;
  /** To the right, in quarters. */
  turns: number;
  label: string;
  /** Stands below it; on yellow when somebody changed it. */
  below: string;
  isChanged: boolean;
}

interface Props<T extends Item> {
  list: React.RefObject<HTMLUListElement | null>;
  /** What the whole grid is called. */
  label: string;
  look: string;
  rows: Row[];
  many: Many<T>;
  change: React.Dispatch<ManyAct>;
  tell: (leaf: T, at: number, row: Row) => Told;
}

/** So far the pointer goes before a press becomes a move. */
const STEADY = 4;
/** So near an edge the grid begins to run, and so fast. */
const [EDGE, SPEED] = [48, 14];

/** The grid as it stands: the size of a cell with its gap, and where the first one begins. */
function measure(list: HTMLElement, count: number) {
  const { columnGap, rowGap, gridTemplateColumns } = getComputedStyle(list);
  const first = list.querySelector("li")!.getBoundingClientRect();
  const [gap, between] = [parseFloat(columnGap), parseFloat(rowGap)];
  const place = list.querySelector(".held")!.getBoundingClientRect();
  return { left: first.left, top: first.top, gap, columns: gridTemplateColumns.split(" ").length, across: first.width + gap, down: first.height + between, above: place.top - first.top, height: place.height, count };
}

/** What goes into one file, in its order. It is moved by hand, or with Ctrl and the arrows. */
export function Leaves<T extends Item>({ list, label, look, rows, many, change, tell }: Props<T>) {
  const [drop, setDrop] = useState<{ left: number; top: number; height: number } | null>(null);
  const held = useRef<HTMLDivElement>(null);
  /** Whether the keyboard is on a leaf; one that goes away tells nobody. */
  const hasKeys = useRef(false);
  const [taken, setTaken] = useState<T | null>(null);
  const { leaves, chosen } = many;
  const isBusy = many.state.is === "working";
  const files = new Map(rows.map((row) => [row.id, row]));
  const active = leaves.some(({ id }) => id === many.at) ? many.at : leaves[0]?.id;

  // The keyboard goes with the leaf it is on.
  useLayoutEffect(() => {
    if (!hasKeys.current) return;
    const leaf = list.current?.querySelector<HTMLElement>(`[data-id="${active}"]`);
    leaf?.focus({ preventScroll: true });
    leaf?.scrollIntoView({ block: "nearest" });
  }, [active, leaves]);

  const press = (event: React.KeyboardEvent) => {
    const at = leaves.findIndex(({ id }) => id === active);
    const { columns } = measure(list.current!, leaves.length);
    const by = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -columns, ArrowDown: columns, Home: -at, End: leaves.length - 1 - at }[event.key];
    const does = {
      Delete: () => change({ do: "remove" }),
      Backspace: () => change({ do: "remove" }),
      Escape: () => change({ do: "chooseAll", is: false }),
      " ": () => change({ do: "choose", id: active!, way: event.ctrlKey ? "more" : "alone" }),
      a: event.ctrlKey ? () => change({ do: "chooseAll", is: true }) : undefined,
    }[event.key];
    if (by !== undefined && event.ctrlKey && Math.abs(by) === 1) change({ do: "step", by: by as 1 | -1 });
    else if (by !== undefined) {
      const next = leaves[Math.min(Math.max(at + by, 0), leaves.length - 1)]!;
      if (next.id !== active || by === 0) change({ do: "choose", id: next.id, way: event.shiftKey ? "upTo" : "alone" });
    } else if (does) does();
    else return;
    event.preventDefault();
  };

  const hold = (leaf: T) => (event: React.PointerEvent<HTMLElement>) => {
    if (event.button !== 0 || isBusy) return;
    const { currentTarget: item, clientX, clientY, pointerId } = event;
    const sheet = list.current!;
    const way = event.ctrlKey ? "more" : event.shiftKey ? "upTo" : "alone";
    const wasChosen = chosen.includes(leaf.id);
    if (way !== "alone" || !wasChosen) change({ do: "choose", id: leaf.id, way });
    let [x, y, isMoving, turn, place] = [clientX, clientY, false, 0, -1];
    const show = () => {
      const { left, top, gap, above, height, ...grid } = measure(sheet, leaves.length);
      const found = slot(x - left, y - top, grid);
      place = found.place;
      const edge = sheet.getBoundingClientRect();
      setDrop({ left: left - edge.left + sheet.scrollLeft + found.column * grid.across - gap / 2, top: top - edge.top + sheet.scrollTop + found.row * grid.down + above, height });
    };
    const run = () => {
      const { top, bottom } = sheet.getBoundingClientRect();
      const before = sheet.scrollTop;
      sheet.scrollTop += y < top + EDGE ? -SPEED : y > bottom - EDGE ? SPEED : 0;
      if (sheet.scrollTop !== before) show();
      if (held.current) held.current.style.translate = `${x}px ${y}px`;
      turn = requestAnimationFrame(run);
    };
    const finish = (isDone: boolean) => {
      cancelAnimationFrame(turn);
      item.onpointermove = item.onpointerup = item.onlostpointercapture = null;
      removeEventListener("keydown", stop, true);
      setDrop(null);
      setTaken(null);
      if (isMoving && isDone) change({ do: "move", before: leaves[place]?.id ?? null });
      else if (!isMoving && way === "alone" && wasChosen) change({ do: "choose", id: leaf.id, way });
    };
    const stop = (key: KeyboardEvent) => {
      if (key.key !== "Escape") return;
      key.stopPropagation();
      finish(false);
    };
    item.setPointerCapture(pointerId);
    item.onpointermove = (moved) => {
      [x, y] = [moved.clientX, moved.clientY];
      if (!isMoving) {
        if (Math.hypot(x - clientX, y - clientY) < STEADY || way === "more") return;
        isMoving = true;
        setTaken(leaf);
        addEventListener("keydown", stop, true);
        turn = requestAnimationFrame(run);
      }
      show();
    };
    item.onpointerup = () => finish(true);
    item.onlostpointercapture = () => finish(false);
  };

  return (
    <>
      <ul
        ref={list} className={look} role="listbox" aria-multiselectable aria-label={label} onKeyDown={(event) => { if (!isBusy && leaves.length > 0) press(event); }}
        onFocus={() => { hasKeys.current = true; }} onBlur={() => { hasKeys.current = false; }}
        // What is being written in a field holds for what is chosen now, not for what is pressed.
        onPointerDownCapture={() => { if (document.activeElement instanceof HTMLInputElement) document.activeElement.blur(); }}
        onPointerDown={(event) => { if (event.target === event.currentTarget && !isBusy) change({ do: "chooseAll", is: false }); }}
      >
        {leaves.map((leaf, at) => {
          const row = files.get(leaf.row)!;
          const isFirst = leaves[at - 1]?.row !== leaf.row;
          const isChosen = chosen.includes(leaf.id);
          const told = tell(leaf, at, row);
          return (
            <li
              key={leaf.id} data-id={leaf.id} data-page={told.wanted} className="leaf" role="option" tabIndex={leaf.id === active ? 0 : -1} aria-selected={isChosen}
              aria-label={told.label} data-moves={(taken !== null && isChosen) || undefined} onPointerDown={hold(leaf)}
            >
              <span className="of" title={nameOf(row)}>{isFirst && nameOf(row)}</span>
              <span className="held"><Sheet told={told} /></span>
              <span className={told.isChanged ? "no mark" : "no"}>{told.below}</span>
            </li>
          );
        })}
        {drop && <li className="drop-here" role="presentation" style={drop} />}
      </ul>
      {taken && (
        <div ref={held} className="taken" style={{ translate: "-100vw" }}>
          <Sheet told={tell(taken, leaves.indexOf(taken), files.get(taken.row)!)} />
          {chosen.length > 1 && <b>{chosen.length}</b>}
        </div>
      )}
    </>
  );
}

/** As large as its place lets it be. */
function Sheet({ told: { picture, ratio: usual, turns } }: { told: Told }) {
  const own = picture?.ratio ?? usual;
  const lies = turns % 2 === 1;
  const ratio = lies ? 1 / own : own;
  return (
    <span className="paper" data-empty={!picture || undefined} style={{ width: `min(100cqw, ${100 * ratio}cqh)`, aspectRatio: ratio }}>
      {picture && <img src={picture.address} alt="" draggable={false} style={{ width: lies ? `${100 * own}%` : "100%", rotate: `${turns * 90}deg` }} />}
    </span>
  );
}
