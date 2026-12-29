import { useEffect, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import { Field } from "./Field.tsx";
import type { act, Row } from "./rows.ts";
import { clock, last, moved, plainClock, pulled } from "./stills.ts";
import { FilmStrip } from "./Stills.tsx";
import { ALL_OF_IT, lasting, placed, type Stretch, written } from "./stretch.ts";
import "./stretch.css";
import { useLarge } from "./useStills.ts";
import { language, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  row: Row;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

const SIDES = ["from", "to"] as const;
const percent = (share: number) => `${Math.min(1, Math.max(0, share)) * 100}%`;

/** Where the part that is kept begins and ends, to write. */
export function StretchFields({ row: { id, file: { name }, measures, stretch }, isDisabled, change }: Omit<Props, "bridge">) {
  const seconds = measures?.seconds ?? 0;
  const { title, wrong, ...called } = words.stretch;
  return (
    <>
      <h2>{title}<span role="status">{lasting(stretch, seconds, language, words.time.s)}</span></h2>
      {SIDES.map((side) => (
        <div key={side} className="line">
          <span>{called[side]}</span>
          <Field
            label={`${name}${words.marks.colon}${called[side]}`} value={stretch[side] === null ? "" : clock(stretch[side], language)} rest={side === "from" ? clock(0, language) : plainClock(seconds, language)}
            example={clock(last(seconds * (side === "from" ? 0.25 : 0.75)), language)} wrong={wrong} isDisabled={isDisabled} canBe={(text) => written(stretch, side, text.trim(), seconds) !== null}
            take={(text) => {
              const next = written(stretch, side, text, seconds);
              if (next) change({ do: "stretch", id, stretch: next });
              return next !== null;
            }}
          />
        </div>
      ))}
    </>
  );
}

/** The whole sound or video as a strip. The part between the two handles is kept. */
export function StretchStrip({ bridge, row, isDisabled, isSmall, change }: Props & { isSmall: boolean }) {
  const { id, file: { path, what }, measures, stretch } = row;
  const seconds = measures?.seconds ?? 0;
  const strip = useRef<HTMLDivElement>(null);
  const newest = useRef<Stretch>(stretch);
  newest.current = stretch;
  const [from, to] = [stretch.from ?? 0, stretch.to ?? seconds];
  const put = (side: keyof Stretch, second: number) => {
    newest.current = placed(newest.current, side, second, seconds);
    change({ do: "stretch", id, stretch: newest.current });
  };
  const hold = (event: React.PointerEvent<HTMLElement>) => {
    if (isDisabled || event.button !== 0) return;
    event.preventDefault();
    const { left, width } = strip.current!.getBoundingClientRect();
    const at = ({ clientX }: { clientX: number }) => pulled((clientX - left) / width, seconds, width);
    const asked = (event.target as HTMLElement).dataset.side as keyof Stretch | undefined;
    // Beside the handles, the nearer one comes.
    const side = asked ?? (Math.abs(at(event) - from) <= Math.abs(at(event) - to) ? "from" : "to");
    const held = event.currentTarget;
    if (!asked) put(side, at(event));
    held.querySelector<HTMLElement>(`[data-side=${side}]`)!.focus({ preventScroll: true });
    held.setPointerCapture(event.pointerId);
    held.onpointermove = (moves) => put(side, at(moves));
    held.onlostpointercapture = () => { held.onpointermove = null; };
  };
  const press = (side: keyof Stretch) => (event: React.KeyboardEvent) => {
    const next = isDisabled ? null : moved(side === "from" ? from : to, seconds, event.key, event.shiftKey);
    if (next === null) return;
    event.preventDefault();
    put(side, next);
  };
  if (seconds <= 0) return null;
  return (
    <div className={isSmall ? "stretch small" : "stretch"}>
      <div ref={strip} className="strip" onPointerDown={hold}>
        {what?.family === "sound" ? <Bars bridge={bridge} path={path} /> : <FilmStrip bridge={bridge} path={path} seconds={seconds} />}
        <div className="gone" style={{ left: 0, width: percent(from / seconds) }} />
        <div className="gone" style={{ right: 0, width: percent(1 - to / seconds) }} />
        <div className="kept" data-chosen={(stretch.from !== null || stretch.to !== null) || undefined} style={{ left: percent(from / seconds), right: percent(1 - to / seconds) }} />
        {SIDES.map((side) => (
          <i
            key={side} role="slider" tabIndex={0} data-side={side} aria-label={words.stretch[side]} aria-disabled={isDisabled} data-chosen={stretch[side] !== null || undefined}
            aria-valuemin={0} aria-valuemax={last(seconds)} aria-valuenow={side === "from" ? from : to} aria-valuetext={clock(side === "from" ? from : to, language)}
            style={{ left: percent((side === "from" ? from : to) / seconds) }} onKeyDown={press(side)}
          />
        ))}
      </div>
      {!isSmall && <div className="times"><span>{clock(0, language)}</span><span>{plainClock(seconds, language)}</span></div>}
    </div>
  );
}

/** The picture where the part begins or ends, whichever was moved last; nothing while neither was. */
export function useEdge(bridge: Bridge, row: Row | undefined): string | undefined {
  const isFilm = row?.file.what?.family === "video";
  const stretch = isFilm ? row!.stretch : ALL_OF_IT;
  const before = useRef(stretch);
  const [second, setSecond] = useState<number | null>(null);
  useEffect(() => {
    const { from, to } = before.current;
    before.current = stretch;
    // The last picture that is kept lies before the end.
    if (stretch.to !== to) setSecond(stretch.to === null ? stretch.from : Math.max(0, stretch.to - 0.1));
    else if (stretch.from !== from) setSecond(stretch.from ?? stretch.to);
  }, [stretch]);
  const picture = useLarge(bridge, isFilm ? row!.file.path : "", second);
  return second === null ? undefined : picture;
}

/** How loud a sound is from its beginning to its end. */
function Bars({ bridge, path }: { bridge: Bridge; path: string }) {
  const [loud, setLoud] = useState<number[]>([]);
  useEffect(() => {
    let isHere = true;
    setLoud([]);
    void bridge.loudness(path).then((found) => { if (isHere) setLoud(found); }, () => undefined);
    return () => { isHere = false; };
  }, [bridge, path]);
  return <div className="run bars">{loud.map((level, place) => <span key={place} style={{ height: percent(0.06 + 0.78 * level) }} />)}</div>;
}
