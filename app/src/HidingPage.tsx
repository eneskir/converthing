import { useEffect, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import "./hiding.css";
import { covered, type Hiding, type HidingAct, isOn, keyOf, type Kind, KINDS, type Mark, ofKind, type Place, places } from "./hiding.ts";
import { Icon } from "./Icon.tsx";
import { nameOf } from "./many.ts";
import { lastPart } from "./path.ts";
import type { act, Desk, Row } from "./rows.ts";
import { SaveIn } from "./SaveIn.tsx";
import { size, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  desk: Desk;
  row: Row;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  hiding: Hiding;
  changeHiding: React.Dispatch<HidingAct>;
  /** How far the file is read, from 0 to 1. */
  read: number;
  make: () => void;
  back: () => void;
}

/** Dots along the longer side, enough for small print on a large screen. */
const FINE = 2000;
/** Smaller than this, in shares of the page, a pull was a click. */
const LEAST = 0.004;

/** On the left a page with all that is covered on it, and on the right what was found. */
export function HidingPage(props: Props) {
  const { hiding, changeHiding } = props;
  const { page, pages, isMarking, isResult, state } = hiding;
  const isBusy = state.is === "working";
  const { area, pageOf, before, next, marked, result } = words.hiding;

  useEffect(() => {
    const press = (event: KeyboardEvent) => {
      if ((event.target as HTMLElement).matches("input:not([type=checkbox])")) return;
      const by = { PageUp: -1, PageDown: 1, ArrowLeft: -1, ArrowRight: 1 }[event.key];
      if (by !== undefined) changeHiding({ do: "page", page: page + by });
      else if (event.key === "Escape" && isMarking) changeHiding({ do: "marking", is: false });
      else return;
      event.preventDefault();
    };
    addEventListener("keydown", press);
    return () => removeEventListener("keydown", press);
  }, [changeHiding, page, isMarking]);

  return (
    <main className="files">
      <div className="left">
        <div className="sheet">
          <div className="stage">
            <Sheet {...props} />
            <div className="joined two-ways" role="group" aria-label={words.hiding.title}>
              {[false, true].map((way) => <button key={String(way)} type="button" aria-pressed={isResult === way} onClick={() => changeHiding({ do: "result", is: way })}>{way ? result : marked}</button>)}
            </div>
          </div>
        </div>
        <div className="under">
          <button type="button" className="act" aria-pressed={isMarking} disabled={isBusy} onClick={() => changeHiding({ do: "marking", is: !isMarking })}><Icon shape="area" />{area}</button>
          <div className="turns">
            {pages > 1 && <button type="button" className="act" aria-label={before} title={before} disabled={page === 0} onClick={() => changeHiding({ do: "page", page: page - 1 })}><Icon shape="back" /></button>}
            <span role="status">{pageOf(page + 1, pages)}</span>
            {pages > 1 && <button type="button" className="act" aria-label={next} title={next} disabled={page === pages - 1} onClick={() => changeHiding({ do: "page", page: page + 1 })}><Icon shape="next" /></button>}
          </div>
        </div>
      </div>
      <aside className="side" aria-label={words.hiding.title}>
        <Says {...props} />
        <Out {...props} />
      </aside>
    </main>
  );
}

const percent = (share: number) => `${share * 100}%`;
const at = ({ left, top, width, height }: Omit<Place, "page">) => ({ left: percent(left), top: percent(top), width: percent(width), height: percent(height) });

/** One page. Each mark on it is turned on and off with a click, and with `isMarking` a part of it is pulled open. */
function Sheet({ bridge, row, hiding, changeHiding }: Props) {
  const { page, isMarking, isResult, marks, areas, state } = hiding;
  const [seen, setSeen] = useState<{ page: number; address: string; ratio: number } | null>(null);
  const [pulled, setPulled] = useState<Omit<Place, "page"> | null>(null);
  const sheet = useRef<HTMLDivElement>(null);
  const isBusy = state.is === "working";

  useEffect(() => {
    let [isHere, address] = [true, null as string | null];
    const take = async () => {
      address = await bridge.leaf(row.file.path, page, FINE);
      const image = new Image();
      image.src = address;
      await image.decode();
      if (isHere) setSeen({ page, address, ratio: image.naturalWidth / image.naturalHeight });
      else URL.revokeObjectURL(address);
    };
    void take().catch(() => undefined);
    return () => {
      isHere = false;
      if (address) URL.revokeObjectURL(address);
    };
  }, [bridge, row.file.path, page]);

  const pull = (event: React.PointerEvent<HTMLElement>) => {
    if (!isMarking || isBusy || event.button !== 0) return;
    event.preventDefault();
    const { currentTarget: held, pointerId } = event;
    const { left, top, width, height } = sheet.current!.getBoundingClientRect();
    const share = ({ clientX, clientY }: { clientX: number; clientY: number }) => [Math.min(Math.max((clientX - left) / width, 0), 1), Math.min(Math.max((clientY - top) / height, 0), 1)] as const;
    const [x, y] = share(event);
    let drawn = { left: x, top: y, width: 0, height: 0 };
    held.setPointerCapture(pointerId);
    held.onpointermove = (moved) => {
      const [across, down] = share(moved);
      drawn = { left: Math.min(x, across), top: Math.min(y, down), width: Math.abs(across - x), height: Math.abs(down - y) };
      setPulled(drawn);
    };
    held.onpointerup = () => {
      if (drawn.width > LEAST && drawn.height > LEAST) changeHiding({ do: "area", place: { page, ...drawn } });
    };
    held.onlostpointercapture = () => {
      held.onpointermove = held.onpointerup = held.onlostpointercapture = null;
      setPulled(null);
    };
  };

  const isHere = seen?.page === page;
  const found = marks ?? [];
  const { names, wanted, areaAt } = words.hiding;
  const says = ({ what, text }: Mark) => `${what === "own" ? wanted : names[what]}${words.marks.colon}${text}`;
  const boxes = (mark: Mark, isCovered: boolean, turn?: () => void) => mark.places.filter((place) => place.page === page).map((place, part) => {
    const look = { key: `${keyOf(mark)} ${part}`, className: "hide", "data-on": isCovered || undefined, style: at(place) };
    // Only the first part of a mark is for the keyboard, as all of them do the same.
    return turn
      ? <button {...look} key={look.key} type="button" tabIndex={part === 0 ? 0 : -1} aria-pressed={isCovered} aria-label={says(mark)} title={says(mark)} disabled={isBusy || isMarking} onClick={turn} />
      : <span {...look} key={look.key} title={says(mark)} />;
  });
  const typed = covered(hiding).filter(({ what }) => what === "own");
  return (
    <div className="room">
      {isHere && (
        <div
          ref={sheet} className="leaf-large" data-result={isResult || undefined} data-marking={isMarking || undefined} style={{ width: `min(100cqw, ${100 * seen.ratio}cqh)`, aspectRatio: seen.ratio }}
          onPointerDown={pull}
        >
          <img src={seen.address} alt={words.hiding.pageOf(page + 1, hiding.pages)} draggable={false} />
          {found.map((mark) => boxes(mark, isOn(hiding, mark), () => changeHiding({ do: "turn", mark })))}
          {typed.map((mark) => boxes(mark, true))}
          {areas.filter((place) => place.page === page).map((place) => (
            <button key={`${place.left} ${place.top} ${place.width}`} type="button" className="hide" data-on style={at(place)} aria-label={areaAt} title={areaAt} disabled={isBusy || isMarking} onClick={() => changeHiding({ do: "clear", place })} />
          ))}
          {pulled && <span className="hide" data-on style={at(pulled)} />}
        </div>
      )}
    </div>
  );
}

function Says({ row, hiding, changeHiding, back }: Props) {
  const { marks, words: wanted, typed, state } = hiding;
  const isBusy = state.is === "working";
  const { title, found, nothing, also, word, missed, pictures } = words.hiding;
  const kinds = KINDS.filter((kind) => ofKind(hiding, kind).length > 0);
  return (
    <div className="says">
      <button type="button" className="act" disabled={isBusy} onClick={back}><Icon shape="back" />{words.hiding.back}</button>
      <h1>{title}</h1>
      <p className="soft cut" title={nameOf(row)}>{nameOf(row)}</p>
      {state.is === "failed" && <p className="made failed" role="alert" title={state.why.detail}>{words.why[state.why.word]}{state.why.bytes !== null && `${words.marks.stop}${words.needs(size(state.why.bytes))}`}</p>}
      {state.is === "done" && (
        <div className="made">
          <p role="status"><Icon shape="ok" /><b>{lastPart(state.output)}</b><span className="weight">{size(state.bytes)}</span></p>
        </div>
      )}
      {marks && (
        <>
          <h2>{found}</h2>
          {kinds.length === 0 ? <p className="soft">{nothing}</p> : <div className="found">{kinds.map((kind) => <OneKind key={kind} kind={kind} hiding={hiding} isBusy={isBusy} changeHiding={changeHiding} />)}</div>}
          <h2><label htmlFor="also">{also}</label></h2>
          {wanted.length > 0 && (
            <div className="found">
              {wanted.map(({ text, marks: own }) => (
                <label key={text}><input type="checkbox" checked disabled={isBusy} onChange={() => changeHiding({ do: "drop", text })} /><b title={text}>{text}</b><span>{own.length}</span></label>
              ))}
            </div>
          )}
          <label className="field">
            <input
              id="also" className="wide" spellCheck={false} maxLength={200} placeholder={word} disabled={isBusy} value={typed.text} onChange={(event) => changeHiding({ do: "type", text: event.target.value })}
              onKeyDown={(event) => { if (event.key === "Enter") changeHiding({ do: "add" }); }}
            />
            {typed.text.trim() !== "" && <span role="status">{typed.marks.length}</span>}
          </label>
          <p className="note">{missed}</p>
          <p className="note">{pictures}</p>
        </>
      )}
    </div>
  );
}

function OneKind({ kind, hiding, isBusy, changeHiding }: { kind: Kind; hiding: Hiding; isBusy: boolean; changeHiding: Props["changeHiding"] }) {
  const all = ofKind(hiding, kind);
  const on = all.filter((mark) => isOn(hiding, mark)).length;
  const box = useRef<HTMLInputElement>(null);
  const isSome = on > 0 && on < all.length;
  useEffect(() => { box.current!.indeterminate = isSome; }, [isSome]);
  return (
    <label>
      <input ref={box} type="checkbox" checked={on === all.length} disabled={isBusy} onChange={() => changeHiding({ do: "kind", kind, isOn: on < all.length })} />
      <b>{words.hiding.names[kind]}</b><span>{isSome ? words.ofAll(on, all.length) : all.length}</span>
    </label>
  );
}

function Out({ bridge, desk, change, hiding, read, make }: Props) {
  const { marks, state } = hiding;
  const isReading = marks === null && state.is === "waiting";
  const go = state.is === "working" ? () => void bridge.stop() : state.is === "done" ? () => void bridge.reveal([state.output]) : make;
  return (
    <div className="out">
      {isReading && <div className="reading"><span className="soft" role="status">{words.hiding.reading}</span><progress max={1} value={read} aria-label={words.hiding.reading} /></div>}
      {state.is === "working" && <div className="way alone"><progress max={1} value={state.done} aria-label={words.hiding.title} /></div>}
      {!isReading && (state.is === "waiting" || state.is === "failed") && marks && <SaveIn bridge={bridge} desk={desk} change={change} />}
      <button type="button" className="go" disabled={(state.is === "waiting" || state.is === "failed") && (marks === null || places(hiding).length === 0)} onClick={(event) => { if (event.detail < 2) go(); }}>
        {state.is === "working" ? words.stop : state.is === "done" ? words.shown : words.hiding.save}
      </button>
    </div>
  );
}
