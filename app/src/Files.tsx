import { useEffect, useRef, useState } from "react";

import { AllPanel } from "./AllPanel.tsx";
import { Apart } from "./Apart.tsx";
import { CodeSheet } from "./Code.tsx";
import type { Bridge } from "./bridge.ts";
import { Cleared } from "./Cleared.tsx";
import { Crop } from "./Crop.tsx";
import { FilePanel } from "./FilePanel.tsx";
import { Glyph } from "./Glyph.tsx";
import { Go } from "./Go.tsx";
import { Icon } from "./Icon.tsx";
import { List } from "./List.tsx";
import { Looks } from "./Looks.tsx";
import { type act, canBeCut, canBeShortened, canBeTouched, codeOf, type Desk, isDrawn, isStanding, isStill, large, results, type Row } from "./rows.ts";
import { type Choice, NONE, part, selected, settle, type Step } from "./selection.ts";
import { Slide } from "./Slide.tsx";
import { Still } from "./Still.tsx";
import { Stills } from "./Stills.tsx";
import { StretchStrip, useEdge } from "./Stretch.tsx";
import { ScanSheet } from "./Scan.tsx";
import { Said } from "./Subtitles.tsx";
import { comesLarge, LARGE_PICTURE } from "./useLooks.ts";
import { useScan } from "./useScan.ts";
import { words } from "./words.ts";

interface Props {
  bridge: Bridge;
  desk: Desk;
  choice: Choice;
  setChoice: (choice: Choice) => void;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  choose: () => void;
  convert: (rows: Row[]) => void;
  leaveOut: (row: Row, layers: string[]) => void;
  /** Opens the pages of these files, or of all, to make one PDF of them. */
  toPages: (ids?: number[], isReadable?: boolean) => void;
  /** Opens the pictures among these files, or among all, to make one video of those. */
  toSlides: (ids?: number[]) => void;
  toHiding: (id: number) => void;
  /** Opens the names that were found in these files, or in all. */
  toNames: (ids?: number[]) => void;
}

/** On the left the files, on the right what happens to them: to all, or to the one that is open. */
export function Files({ bridge, desk, choice, setChoice, change, choose, convert, leaveOut, toPages, toSlides, toHiding, toNames }: Props) {
  const one = large(desk);
  const from = useRef<number | null>(null);
  const list = useRef<HTMLUListElement>(null);
  if (one) from.current = one.id;
  const isBusy = desk.underWay !== null;
  const isAlone = desk.rows.length === 1;
  const whole = useLargePicture(bridge, one, isAlone);
  const picture = useEdge(bridge, one) ?? whole;
  const isLarge = one !== undefined && isAlone;
  const scan = useScan(bridge, isLarge ? one : undefined, desk, change);
  const seenScan = scan?.seen;
  const chosen = selected(desk, choice);
  const isCompared = isLarge && one.state.is === "done" && one.state.canCompare && !isStill(one, desk);
  const shown = (picture: string | null | undefined) => isLarge && (
    <div className="look">
      {picture && canBeCut(one, desk) && one.measures?.size
        ? <Crop picture={picture} size={one.measures.size} cut={one.cut} isSmall={false} isDisabled={isBusy} change={(cut) => change({ do: "cut", id: one.id, cut })} />
        : picture ? <img src={picture} alt="" /> : <div className="none"><Glyph family={one.file.what?.family ?? null} />{picture === null && one.password === null && !canBeShortened(one, desk) && <p>{words.noPicture}</p>}</div>}
      <Said bridge={bridge} row={one} desk={desk} />
    </div>
  );
  const isCleared = isLarge && one.touch.noGround && canBeTouched(one, desk) && !isCompared;
  const seen = isCleared ? <Cleared bridge={bridge} row={one} isSmall={false}>{(cleared) => shown(cleared ?? picture)}</Cleared> : shown(picture);
  // With two or more chosen, the panel and its buttons are for those alone.
  const several = !isAlone && chosen.length > 1 ? part(desk, chosen) : null;
  const take = (step: Step) => {
    setChoice(step.choice);
    change({ do: "open", id: step.open });
  };
  useEffect(() => {
    const step = settle(desk, choice);
    if (step) take(step);
  }, [desk.rows, desk.open, choice]);
  const takeOff = () => {
    // All of them leave like a cleared list, which can be put back.
    if (!several || several.rows.length === desk.rows.length) change({ do: "clear" });
    else chosen.forEach((id) => change({ do: "remove", id }));
    setChoice(NONE);
  };
  return (
    <main className="files">
      <div className="left">
        <div className="sheet">
          {!isLarge && <List list={list} bridge={bridge} desk={desk} change={change} choice={choice} take={take} takeOff={takeOff} from={from.current} />}
          {isLarge && isDrawn(one, desk) && <Looks bridge={bridge} row={one} isDisabled={isBusy} change={change} />}
          {isLarge && codeOf(one) && <CodeSheet bridge={bridge} path={one.file.path} sort={codeOf(one)!} />}
          {isLarge && isStill(one, desk) && <Stills bridge={bridge} row={one} desk={desk} picture={picture} isSmall={false} isDisabled={isBusy} change={change} list={list} />}
          {isLarge && isStanding(one, desk) && <div className="look still"><Still bridge={bridge} row={one} look="" /></div>}
          {isLarge && !isDrawn(one, desk) && !isStill(one, desk) && !isStanding(one, desk) && !codeOf(one) && (
            scan && seenScan ? <ScanSheet bridge={bridge} row={one} scan={{ ...scan, seen: seenScan }} /> : isCompared ? <Apart key={results(one)[0]} bridge={bridge} row={one} isSmall={false} hasScale={canBeCut(one, desk)}>{seen}</Apart> : seen
          )}
          {isLarge && canBeShortened(one, desk) && !isStill(one, desk) && !isDrawn(one, desk) && <StretchStrip bridge={bridge} row={one} isDisabled={isBusy} isSmall={false} change={change} />}
        </div>
        <div className="under">
          <button type="button" className="act" disabled={isBusy} onClick={choose}><Icon shape="plus" />{words.add}</button>
          <button type="button" className="act clear" disabled={isBusy} onClick={takeOff}>{isAlone || several ? words.takeOff : words.clear}</button>
        </div>
        {(!isLarge || (isStill(one, desk) && one.stills.way === "several")) && <Slide key={String(isLarge)} of={list} />}
      </div>
      <aside className="side" aria-label={words.makeIt}>
        {one
          ? <FilePanel key={one.id} bridge={bridge} row={one} desk={desk} scan={scan} picture={isLarge ? undefined : (picture ?? one.picture)} change={change} leaveOut={leaveOut} toPages={(isReadable) => toPages(undefined, isReadable)} toHiding={() => toHiding(one.id)} toNames={() => toNames([one.id])} />
          : <AllPanel bridge={bridge} desk={several ?? desk} isPart={several !== null} change={change} toPages={() => toPages(several ? chosen : undefined)} toSlides={() => toSlides(several ? chosen : undefined)} toNames={() => toNames(several ? chosen : undefined)} />}
        <Go bridge={bridge} desk={several ?? desk} every={desk.rows} one={isAlone ? undefined : one} change={change} isHeld={(Boolean(one?.cut) && picture === undefined) || desk.rows.some((row) => row.isRead)} convert={convert} />
      </aside>
    </main>
  );
}

/** Undefined until it is known whether there is one. */
/** Undefined while it is not there yet, null when there is none. */
function useLargePicture(bridge: Bridge, row: Row | undefined, isAlone: boolean): string | null | undefined {
  const file = row?.file;
  const isKnown = row !== undefined && (row.isLarge === true || comesLarge(row, isAlone));
  const [picture, setPicture] = useState<string | null>();
  useEffect(() => {
    setPicture(undefined);
    if (!file || isKnown) return undefined;
    let isHere = true;
    const asked = bridge.preview(file.path, LARGE_PICTURE).catch(() => null);
    void asked.then((address) => { if (isHere) setPicture(address); });
    return () => {
      isHere = false;
      void asked.then((address) => { if (address) URL.revokeObjectURL(address); });
    };
  }, [bridge, file, isKnown]);
  return row?.isLarge ? row.picture : isKnown ? undefined : picture;
}
