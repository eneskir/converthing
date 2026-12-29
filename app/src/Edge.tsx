import { useEffect, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import "./edge.css";
import { ending, words } from "./words.ts";

/** Stands for the row that converts nothing. */
const LIST = "list";

/** What files can become that are dragged to the edge of the screen. */
export function Edge({ bridge }: { bridge: Bridge }) {
  const [endings, setEndings] = useState<string[]>([]);
  const [aimed, setAimed] = useState<string | null>(null);
  const rows = useRef<HTMLUListElement>(null);
  useEffect(() => bridge.edge.onCome(() => {
    setAimed(null);
    void bridge.edge.endings().then(setEndings);
  }), [bridge]);
  useEffect(() => bridge.edge.onDrag((at, isDropped) => {
    // Between two rows it is still the nearer one, so that nothing falls through.
    const all = [...(rows.current?.children ?? [])] as HTMLElement[];
    const middle = (row: HTMLElement) => { const { top, height } = row.getBoundingClientRect(); return top + height / 2; };
    const near = at && all.sort((one, other) => Math.abs(middle(one) - at.y) - Math.abs(middle(other) - at.y))[0]?.dataset.ending;
    setAimed(isDropped ? null : near ?? null);
    if (isDropped && near) void bridge.edge.drop(near === LIST ? null : near);
  }), [bridge]);
  return (
    <ul ref={rows} className="edge">
      {[...endings, LIST].map((one) => <li key={one} data-ending={one} data-aimed={one === aimed || undefined}>{one === LIST ? words.edge.list : ending(one)}</li>)}
    </ul>
  );
}
