import { useEffect, useRef, useState } from "react";

import type { Bridge, Compared } from "./bridge.ts";
import type { Area } from "./crop.ts";
import type { Row } from "./rows.ts";
import "./apart.css";
import { language, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  row: Row;
  /** In the panel of one file among others. */
  isSmall: boolean;
  /** Whether the line for the scale of a cut stands below the original. */
  hasScale?: boolean;
  /** What is seen of the original while nobody compares. */
  children: React.ReactNode;
}

const SIDES = ["original", "result", "difference"] as const;
const LARGE = 1600;

/** The original, what became of it, and where the two differ, at the same place and in the same size. */
export function Apart({ bridge, row, isSmall, hasScale, children }: Props) {
  const [side, setSide] = useState<(typeof SIDES)[number]>("original");
  const [middle, setMiddle] = useState<[number, number] | null>(null);
  const [isAsked, setAsked] = useState(false);
  const [room, setRoom] = useState<[number, number]>([0, 0]);
  const place = useRef<HTMLDivElement>(null);
  const size = useRef<[number, number] | null>(null);
  const view = middle && size.current ? around(middle, size.current, room) : null;
  const { found, isWaiting, hasFailed } = useCompared(bridge, row, isAsked ? { view, longest: view ? Math.max(...room) : LARGE } : null);
  if (found && !view) size.current = found.size;
  useEffect(() => {
    const look = new ResizeObserver(() => {
      const scale = window.devicePixelRatio;
      setRoom([Math.round(place.current!.clientWidth * scale), Math.round(place.current!.clientHeight * scale)]);
    });
    look.observe(place.current!);
    return () => look.disconnect();
  }, []);
  const choose = (next: (typeof SIDES)[number]) => {
    setSide(next);
    if (next !== "original") setAsked(true);
  };
  const isLarge = size.current !== null && (size.current[0] > room[0] || size.current[1] > room[1]);
  const kept = ([across, down]: [number, number]): [number, number] => {
    const [wide, high] = size.current!;
    const { left, top, width, height } = around([across, down], [wide, high], room);
    return [left + width / 2, top + height / 2];
  };
  const step = (event: React.KeyboardEvent) => {
    const way = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[event.key];
    if (!view || !middle || !way) return;
    event.preventDefault();
    const [wide, high] = size.current!;
    setMiddle(kept([middle[0] + (way[0]! * room[0]) / 4 / wide, middle[1] + (way[1]! * room[1]) / 4 / high]));
  };
  const hold = (event: React.PointerEvent<HTMLElement>) => {
    if (!view || !middle || event.button !== 0) return;
    event.preventDefault();
    const held = event.currentTarget;
    const [wide, high] = size.current!;
    const { clientX, clientY } = event;
    const scale = window.devicePixelRatio;
    const at = (moves: PointerEvent) => kept([middle[0] - ((moves.clientX - clientX) * scale) / wide, middle[1] - ((moves.clientY - clientY) * scale) / high]);
    held.setPointerCapture(event.pointerId);
    held.onpointermove = (moves) => setMiddle(at(moves));
    held.onlostpointercapture = () => { held.onpointermove = null; };
  };
  // A photo is still cut where it is seen; of a film and of a page, the same moment and place as those of the result are shown.
  const isItself = side === "original" && !view && (!found || row.file.what?.family === "picture");
  const picture = found && { original: found.before, result: found.after, difference: found.difference }[side];
  const whole = (1).toLocaleString(language, { style: "percent" });
  const note = isWaiting ? words.apart.waits : hasFailed ? words.noPicture : side === "difference" && found ? (found.most === 0 ? words.apart.none : words.apart.stronger(found.stronger)) : "";
  return (
    <div className={isSmall ? "apart small" : "apart"}>
      <div ref={place} className="seen" data-moves={view !== null || undefined} data-scale={hasScale || undefined} onPointerDown={hold} onKeyDown={step} {...(view && { tabIndex: 0, role: "group", "aria-label": `${words.apart[side]}${words.marks.comma}${whole}` })}>
        {isItself || !picture ? children : <img src={picture} alt="" draggable={false} data-exact={view !== null || undefined} />}
      </div>
      <div className="sides kinds">
        <div className="joined">
          {SIDES.map((one) => <button key={one} type="button" aria-pressed={one === side} onClick={() => choose(one)}>{words.apart[one]}</button>)}
        </div>
        {isLarge && found && <button type="button" className="act" aria-pressed={view !== null} onClick={() => setMiddle(view ? null : [0.5, 0.5])}>{whole}</button>}
        <small role="status">{note}</small>
      </div>
    </div>
  );
}

/** The part around this place that fills the room dot by dot. */
function around([across, down]: [number, number], [wide, high]: [number, number], [width, height]: [number, number]): Area {
  const [part, tall] = [Math.min(1, width / wide), Math.min(1, height / high)];
  const kept = (middle: number, long: number) => Math.min(1 - long, Math.max(0, middle - long / 2));
  return { left: kept(across, part), top: kept(down, tall), width: part, height: tall };
}

interface Asked {
  view: Area | null;
  longest: number;
}

/** The pictures of both; while others are made, those that are there stay. */
function useCompared(bridge: Bridge, row: Row, asked: Asked | null): { found: Compared | null; isWaiting: boolean; hasFailed: boolean } {
  const [found, setFound] = useState<Compared | null>(null);
  const [hasFailed, setFailed] = useState(false);
  const [answered, setAnswered] = useState<string | null>(null);
  const wanted = useRef<string>(null);
  const isBusy = useRef(false);
  const isHere = useRef(true);
  const output = row.state.is === "done" ? row.state.output : null;
  const key = asked && output ? JSON.stringify(asked) : null;
  wanted.current = key;
  useEffect(() => {
    isHere.current = true;
    return () => { isHere.current = false; };
  }, []);
  useEffect(() => () => {
    if (found) [found.before, found.after, found.difference].forEach((address) => URL.revokeObjectURL(address));
  }, [found]);
  useEffect(() => {
    if (key === null || isBusy.current) return;
    const go = async () => {
      isBusy.current = true;
      for (let last: string | null = null; isHere.current && wanted.current !== null && wanted.current !== last;) {
        last = wanted.current;
        const { view, longest } = JSON.parse(last) as Asked;
        const begins = row.stretch.from ?? 0;
        const long = (row.stretch.to ?? row.measures?.seconds ?? 0) - begins;
        const pair = { original: row.file.path, result: output!, at: Math.floor(long * 5) / 10, begins, page: 0, area: row.cut?.area ?? null, view, longest };
        const next = await bridge.compare(pair).catch(() => null);
        if (!isHere.current) return;
        setFailed(next === null);
        setAnswered(last);
        if (next) setFound(next);
      }
      isBusy.current = false;
    };
    void go();
  }, [bridge, key]);
  return { found, isWaiting: key !== null && key !== answered, hasFailed };
}
