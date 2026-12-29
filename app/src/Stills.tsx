import { useRef } from "react";

import type { Bridge } from "./bridge.ts";
import { Crop } from "./Crop.tsx";
import { type Cut, type Dots, read, told } from "./cut.ts";
import { Field } from "./Field.tsx";
import { type act, canBeCut, type Desk, type Row } from "./rows.ts";
import { clock, every, fitted, last, moved, plainClock, pulled, readCount, readEvery, readMoment, type Stills as Chosen, WAYS } from "./stills.ts";
import "./stills.css";
import { length } from "./stretch.ts";
import { useBest, useCount, useInSight, useLarge, useSheet, useSmall } from "./useStills.ts";
import { language, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  row: Row;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

interface ViewProps extends Props {
  desk: Desk;
  /** What is seen of the video until there is more. */
  picture: string | null | undefined;
  /** In the panel of one file among others. */
  isSmall: boolean;
  /** Is given the grid of several pictures, which has no scrollbar of its own. */
  list?: React.RefObject<HTMLUListElement | null>;
}

const WIDE: Dots = [16, 9];
const percent = (share: number) => `${share * 100}%`;

/** What becomes of a video that ends as a picture, or as several. */
export function Stills(props: ViewProps) {
  const { row: { stills: { way } }, isSmall, list } = props;
  if (way === "sheet") return <Page {...props} />;
  if (way === "several" && !isSmall && list) return <Several {...props} list={list} />;
  return <Moment {...props} />;
}

/** The single picture and, below it, the whole video as a strip, on which another one is chosen. */
function Moment({ bridge, row, desk, isDisabled, change, picture, isSmall }: ViewProps) {
  const { id, file: { path }, measures, cut, stills } = row;
  const seconds = measures?.seconds ?? 0;
  const size = measures?.size ?? WIDE;
  const isOne = stills.way !== "several";
  const best = useBest(bridge, path, isOne && stills.at === null);
  const chosen = useLarge(bridge, path, isOne ? stills.at : null);
  const second = stills.at ?? best?.second ?? null;
  const asked = stills.at === null ? best?.picture : chosen;
  const seen = useRef<{ path: string; picture: string }>(null);
  if (asked) seen.current = { path, picture: asked };
  // Until the next one is there, the last one stays.
  const shown = asked ?? (isOne && seen.current?.path === path ? seen.current.picture : picture);
  const take = (at: number) => change({ do: "stills", id, stills: { ...stills, at } });
  return (
    <div className={isSmall ? "film small" : "film"}>
      <div className="now">
        {shown && cut && canBeCut(row, desk)
          ? <Crop picture={shown} size={size} cut={cut} isSmall isDisabled={isDisabled} change={(next) => change({ do: "cut", id, cut: next })} />
          : <div className="shot" style={{ aspectRatio: size.join(" / "), width: `min(100cqw, ${(size[0] / size[1]) * 100}cqh)` }}>{shown && <img src={shown} alt="" />}</div>}
      </div>
      {isOne && seconds > 0 && <Strip bridge={bridge} path={path} seconds={seconds} second={second} isDisabled={isDisabled} take={take} />}
      {isOne && seconds > 0 && !isSmall && <div className="times"><span>{clock(0, language)}</span><span>{plainClock(seconds, language)}</span></div>}
    </div>
  );
}

const ON_THE_STRIP = 12;

interface StripProps {
  bridge: Bridge;
  path: string;
  seconds: number;
  /** Null while the best one is looked for. */
  second: number | null;
  isDisabled: boolean;
  take: (second: number) => void;
}

function Strip({ bridge, path, seconds, second, isDisabled, take }: StripProps) {
  const strip = useRef<HTMLDivElement>(null);
  const handle = useRef<HTMLElement>(null);
  const hold = (event: React.PointerEvent<HTMLElement>) => {
    if (isDisabled || event.button !== 0) return;
    event.preventDefault();
    const { left, width } = strip.current!.getBoundingClientRect();
    const held = event.currentTarget;
    const follow = ({ clientX }: { clientX: number }) => take(pulled((clientX - left) / width, seconds, width));
    follow(event);
    handle.current?.focus({ preventScroll: true });
    held.setPointerCapture(event.pointerId);
    held.onpointermove = follow;
    held.onlostpointercapture = () => { held.onpointermove = null; };
  };
  const press = (event: React.KeyboardEvent) => {
    const to = isDisabled ? null : moved(second ?? 0, seconds, event.key, event.shiftKey);
    if (to === null) return;
    event.preventDefault();
    take(to);
  };
  return (
    <div ref={strip} className="strip" onPointerDown={hold}>
      <FilmStrip bridge={bridge} path={path} seconds={seconds} />
      <i
        ref={handle} role="slider" tabIndex={0} aria-label={words.stills.time} aria-disabled={isDisabled} hidden={second === null}
        aria-valuemin={0} aria-valuemax={last(seconds)} aria-valuenow={second ?? 0} aria-valuetext={clock(second ?? 0, language)}
        style={{ left: percent(Math.min(1, (second ?? 0) / seconds)) }} onKeyDown={press}
      />
    </div>
  );
}

/** Pictures from the beginning to the end of a video, side by side. */
export function FilmStrip({ bridge, path, seconds }: Pick<StripProps, "bridge" | "path" | "seconds">) {
  return (
    <div className="run">
      {Array.from({ length: ON_THE_STRIP }, (_, place) => <Small key={place} bridge={bridge} path={path} second={middle(place, seconds)} />)}
    </div>
  );
}

const middle = (place: number, seconds: number) => Math.round(((place + 0.5) / ON_THE_STRIP) * seconds * 10) / 10;

function Small({ bridge, path, second }: { bridge: Bridge; path: string; second: number }) {
  const picture = useSmall(bridge, path, second);
  return picture ? <img src={picture} alt="" draggable={false} /> : <span />;
}

/** One picture every few seconds, each with its time. */
function Several({ bridge, row, desk, list }: ViewProps & { list: React.RefObject<HTMLUListElement | null> }) {
  const { file: { path }, measures, cut, stills, stretch } = row;
  const step = every(stills, length(stretch, measures?.seconds ?? 0));
  const count = useCount(bridge, path, step, stretch) ?? 0;
  const part = canBeCut(row, desk) ? cut : null;
  const [width, height] = part?.size ?? measures?.size ?? WIDE;
  const { from, to, above, below } = useInSight(list, count, width / height);
  return (
    <ul ref={list} className="leaves stills" aria-label={words.kinds.picture(count)} data-tall={height > width || undefined} style={{ "--shape": `${width} / ${height}` } as React.CSSProperties}>
      {above > 0 && <li key="above" aria-hidden="true" style={{ height: above }} className="room" />}
      {Array.from({ length: to - from }, (_, place) => <Leaf key={from + place} bridge={bridge} path={path} second={(stretch.from ?? 0) + (from + place) * step} part={part} />)}
      {below > 0 && <li key="below" aria-hidden="true" style={{ height: below }} className="room" />}
    </ul>
  );
}

function Leaf({ bridge, path, second, part }: { bridge: Bridge; path: string; second: number; part: Cut | null }) {
  const picture = useSmall(bridge, path, second);
  const kept = part && { objectViewBox: `inset(${[part.area.top, 1 - part.area.left - part.area.width, 1 - part.area.top - part.area.height, part.area.left].map((share) => percent(Math.max(0, share))).join(" ")})` };
  return (
    <li className="leaf">
      <span className="paper" data-empty={!picture || undefined}>{picture && <img src={picture} alt="" style={kept as React.CSSProperties} />}</span>
      <span className="no">{clock(second, language)}</span>
    </li>
  );
}

/** The sheet as it will be. */
function Page({ bridge, row: { file: { path }, stills }, isSmall }: ViewProps) {
  const { sheet, done } = useSheet(bridge, path, stills.count, true);
  const [width, height] = sheet?.size ?? [3, 2];
  return (
    <div className={isSmall ? "onpage small" : "onpage"}>
      <span className="paper" data-empty={!sheet || undefined} style={{ aspectRatio: `${width} / ${height}`, width: `min(100cqw, ${(width / height) * 100}cqh)` }}>
        {sheet ? <img src={sheet.picture} alt="" /> : sheet === null ? words.noPicture : <progress max={1} value={done} aria-label={words.stills.ways.sheet} />}
      </span>
    </div>
  );
}

/** Which pictures are made, and what belongs to that choice. */
export function StillsFields({ bridge, row, canMove, isDisabled, change }: Omit<Props, "desk"> & { canMove: boolean }) {
  const { id, file: { name, path }, measures, stills, stretch } = row;
  const seconds = measures?.seconds ?? 0;
  const isSheet = stills.way === "sheet";
  const way = stills.way === "moving" && !canMove ? "one" : stills.way;
  const step = every(stills, length(stretch, seconds));
  const count = useCount(bridge, path, way === "several" ? step : null, stretch);
  const { sheet } = useSheet(bridge, path, stills.count, isSheet);
  const set = (next: Partial<Chosen>) => { change({ do: "stills", id, stills: { ...stills, ...next } }); return true; };
  const inSeconds = (second: number) => `${second.toLocaleString(language, { useGrouping: false })} ${words.time.s}`;
  const of = (label: string) => `${name}${words.marks.colon}${label}`;
  const { ways, time, best, between, howMany, page, wrongTime, wrongBetween, wrongCount } = words.stills;
  return (
    <>
      <h2>{words.stills.title}<span role="status">{count ? words.kinds.picture(count) : null}</span></h2>
      <div className="kinds ways">
        <div className="joined">
          {WAYS.filter((one) => one !== "moving" || canMove).map((one) => <button key={one} type="button" aria-pressed={one === way} disabled={isDisabled} onClick={() => set({ way: one })}>{ways[one]}</button>)}
        </div>
      </div>
      {way === "one" && seconds > 0 && (
        <div className="line">
          <span>{time}</span>
          <Field
            label={of(time)} value={stills.at === null ? "" : clock(stills.at, language)} rest={best} example={clock(last(seconds / 2), language)} wrong={wrongTime(plainClock(seconds, language))} isDisabled={isDisabled}
            canBe={(text) => readMoment(text, seconds) !== null} take={(text) => set({ at: readMoment(text, seconds) })}
          />
        </div>
      )}
      {way === "several" && (
        <div className="line">
          <span>{between}</span>
          <Field
            label={of(between)} value={inSeconds(step)} rest="" example={inSeconds(5)} wrong={wrongBetween} isDisabled={isDisabled}
            canBe={(text) => readEvery(text) !== null} take={(text) => set({ every: readEvery(text) })}
          />
        </div>
      )}
      {isSheet && (sheet?.count || stills.count !== null) && (
        <div className="line">
          <span>{howMany}</span>
          <Field
            label={of(howMany)} value={stills.count === null ? "" : String(stills.count)} rest={String(sheet?.count ?? "")} example="20" wrong={wrongCount} isDisabled={isDisabled}
            canBe={(text) => readCount(text) !== null} take={(text) => set({ count: readCount(text) })}
          />
        </div>
      )}
      {isSheet && (
        <div className="line">
          <span>{page}</span>
          <Field
            label={of(page)} value={stills.size === null ? "" : sheet ? told(fitted(sheet.size, stills.size)) : stills.size.filter(Boolean).join(" × ")} rest={words.original} example="2400 × 1600" wrong={words.wrongDots} isDisabled={isDisabled}
            canBe={(text) => read(text) !== null} take={(text) => set({ size: read(text) })}
          />
        </div>
      )}
    </>
  );
}
