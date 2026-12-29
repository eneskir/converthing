import { useEffect, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import { Icon } from "./Icon.tsx";
import { Picker } from "./Picker.tsx";
import { hasPages, type Desk, type Row } from "./rows.ts";
import "./scan.css";
import { type At, fixOf, hard, isAt, nameOfLanguage, nextHard, type Seen, type SeenPage, type SeenWord, wordAt } from "./scan.ts";
import type { Scan } from "./useScan.ts";
import { language, words } from "./words.ts";

/** Dots along the longer side, enough to read small print. */
const FINE = 2000;

/** The page as it was scanned, or as it was read. */
export function ScanSheet({ bridge, row, scan }: { bridge: Bridge; row: Row; scan: Scan & { seen: Seen } }) {
  const { seen: { pages }, place, isScan, open, look, show, turn } = scan;
  const page = pages[place]!;
  const picture = useLeaf(bridge, row.file.path, page.page);
  const { pageOf, before, next } = words.hiding;
  return (
    <div className="stage">
      <div className="room">
        <div className="leaf-large read" style={{ width: `min(100cqw, ${(100 * page.width) / page.height}cqh)`, aspectRatio: page.width / page.height }}>
          {isScan ? picture && <img src={picture} alt={words.scan.scan} draggable={false} /> : <Read page={page} row={row} open={open} look={look} />}
          {!isScan && open?.page === page.page && <Editor key={`${open.line} ${open.word}`} at={open} row={row} scan={scan} picture={picture} />}
        </div>
      </div>
      <div className="ways">
        <div className="joined two-ways" role="group" aria-label={words.scan.scanned}>
          {[true, false].map((way) => <button key={String(way)} type="button" aria-pressed={isScan === way} onClick={() => show(way)}>{way ? words.scan.scan : words.scan.document}</button>)}
        </div>
        {pages.length > 1 && (
          <div className="turns">
            <button type="button" className="act" aria-label={before} title={before} disabled={place === 0} onClick={() => turn(place - 1)}><Icon shape="back" /></button>
            <span role="status">{pageOf(place + 1, pages.length)}</span>
            <button type="button" className="act" aria-label={next} title={next} disabled={place === pages.length - 1} onClick={() => turn(place + 1)}><Icon shape="next" /></button>
          </div>
        )}
      </div>
    </div>
  );
}

const percent = (share: number) => `${share * 100}%`;

/** The words where they stand, in the font they were found to have. Each can be written anew. */
function Read({ page, row, open, look }: { page: SeenPage; row: Row; open: At | null; look: (at: At) => void }) {
  const { width, height, family } = page;
  const { fixes } = row.reading;
  const at = ({ line, word }: SeenWord): At => ({ page: page.page, line, word });
  const own = (word: SeenWord) => fixOf(fixes, at(word))?.text ?? word.text;
  const box = ({ left, width: wide, base, size }: SeenWord) => ({ left: percent(left / width), top: percent((base - 0.86 * size) / height), width: percent(wide / width), height: percent((1.16 * size) / height) });
  return (
    <>
      <svg viewBox={`0 0 ${width} ${height}`} role="img" aria-label={words.scan.document} fontFamily={family ? `"${family}", serif` : "serif"}>
        {page.rules.map(([left, top, wide, high]) => <rect key={`${left} ${top}`} x={left} y={top} width={Math.max(wide, 0.4)} height={Math.max(high, 0.4)} />)}
        {page.words.map((word) => {
          const text = own(word);
          return text && (
            <text key={`${word.line} ${word.word}`} x={word.left} y={word.base} fontSize={word.size} fontWeight={word.isBold ? 700 : 400} {...(text === word.text && { textLength: word.width, lengthAdjust: "spacingAndGlyphs" })} onClick={() => look(at(word))}>{text}</text>
          );
        })}
      </svg>
      {page.words.filter((word) => word.other !== null && !fixOf(fixes, at(word))).map((word) => (
        <button key={`${word.line} ${word.word}`} type="button" className="hard" style={box(word)} aria-label={`${words.scan.hard}${words.marks.colon}${word.text}`} onClick={() => look(at(word))} />
      ))}
      {open?.page === page.page && page.words.filter((word) => isAt(at(word), open)).map((word) => <span key="open" className="opened" style={box(word)} />)}
    </>
  );
}

/** The room for the part of the scan, in dots of the window, and what of it the word may fill. */
const [WIDE, HIGH, FILLED] = [328, 80, 0.62];

/** The word as it was scanned, and what it says. */
function Editor({ at, row, scan, picture }: { at: At; row: Row; scan: Scan & { seen: Seen }; picture: string | null }) {
  const word = wordAt(scan.seen, at)!;
  const { fixes } = row.reading;
  const [text, setText] = useState(fixOf(fixes, at)?.text ?? word.text);
  const [size, setSize] = useState<[number, number] | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // On top of everything, but the page below can still be used.
    frame.current!.showPopover();
    field.current!.focus();
    field.current!.select();
  }, []);
  const isLast = nextHard(scan.seen, [...fixes, { ...at, text }], at) === null;
  const keep = () => scan.fix({ ...at, text: text.trim() }, true);
  const [left, top, wide, high] = word.place;
  const scale = size ? Math.min((WIDE * FILLED * 1.3) / (wide * size[0]), (HIGH * FILLED) / (high * size[1])) : 0;
  return (
    <div
      ref={frame} popover="manual" className="editor" role="dialog" aria-label={words.scan.hard}
      onKeyDown={(event) => { if (event.key === "Escape") { event.stopPropagation(); scan.look(null); } }}
    >
      <div className="piece">
        {picture && (
          <img
            src={picture} alt={words.scan.scan} draggable={false} onLoad={({ currentTarget: { naturalWidth, naturalHeight } }) => setSize([naturalWidth, naturalHeight])}
            style={size ? { width: size[0] * scale, height: size[1] * scale, left: WIDE / 2 - (left + wide / 2) * size[0] * scale, top: HIGH / 2 - (top + high / 2) * size[1] * scale } : { visibility: "hidden" }}
          />
        )}
      </div>
      <form onSubmit={(event) => { event.preventDefault(); keep(); }}>
        <label className="field"><input ref={field} className="wide" aria-label={words.scan.text} spellCheck={false} maxLength={200} value={text} onChange={(event) => setText(event.target.value)} /></label>
        <button type="submit" className="plain">{isLast ? words.scan.last : words.scan.next}</button>
      </form>
    </div>
  );
}

function useLeaf(bridge: Bridge, path: string, page: number): string | null {
  const [seen, setSeen] = useState<{ key: string; address: string } | null>(null);
  const key = `${path} ${page}`;
  useEffect(() => {
    let isHere = true;
    const asked = bridge.leaf(path, page, FINE).catch(() => null);
    void asked.then((address) => { if (isHere && address) setSeen({ key, address }); });
    return () => {
      isHere = false;
      void asked.then((address) => { if (address) URL.revokeObjectURL(address); });
    };
  }, [bridge, path, page]);
  return seen?.key === key ? seen.address : null;
}

/** What can be wished for the pages that are read. */
export function ScanFields({ row, desk, scan, isDisabled }: { row: Row; desk: Desk; scan: Scan; isDisabled: boolean }) {
  const { seen, read, look, wish } = scan;
  const { reading } = row;
  const said = words.scan;
  if (!seen) return <div className="reading"><span className="soft" role="status">{words.hiding.reading}</span><progress max={1} value={read} aria-label={words.hiding.reading} /></div>;
  const left = hard(seen, reading.fixes);
  const isHard = hard(seen, []).length > 0;
  const current = reading.language ?? seen.pages[0]!.language;
  const named = (tag: string) => nameOfLanguage(tag, language);
  return (
    <>
      {seen.languages.length > 1 && (
        <div className="line">
          <span>{said.language}</span>
          <Picker
            label={`${said.language}${words.marks.colon}${named(current)}`} shown={named(current)} look={reading.language ? "pick more chosen" : "pick more"} current={current} isChanged={false} isDisabled={isDisabled}
            choices={seen.languages.map((tag) => ({ ending: tag, told: named(tag) }))}
            choose={(tag) => { if (tag !== current) wish({ language: tag, fixes: [] }); }}
          />
        </div>
      )}
      {isHard && (
        <div className="line">
          <span>{said.hard}</span>
          <button type="button" className="box" disabled={isDisabled || left.length === 0} onClick={() => look(left[0]!)}>{left.length === 0 ? said.none : said.count(left.length)}</button>
        </div>
      )}
      {hasPages(row, desk) && (
        <>
          <h2>{said.matters}</h2>
          <div className="joined two-looks" role="group" aria-label={said.matters}>
            {[true, false].map((way) => <button key={String(way)} type="button" aria-pressed={reading.keepsLines === way} disabled={isDisabled} onClick={() => wish({ keepsLines: way })}>{way ? said.look : said.editing}</button>)}
          </div>
        </>
      )}
    </>
  );
}
