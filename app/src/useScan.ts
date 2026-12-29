import { useEffect, useState } from "react";

import type { Bridge } from "./bridge.ts";
import { type act, becomesDocument, type Desk, type Row } from "./rows.ts";
import { type At, type Fix, nextHard, type Reading, type Seen, withFix } from "./scan.ts";

export interface Scan {
  /** Null while it is read. */
  seen: Seen | null;
  /** How far, from 0 to 1. */
  read: number;
  /** The page that is shown, by its place among those that were read. */
  place: number;
  isScan: boolean;
  /** The word that somebody looks at. */
  open: At | null;
  turn: (place: number) => void;
  show: (isScan: boolean) => void;
  look: (at: At | null) => void;
  /** Keeps what somebody wrote for a word, and goes on to the next one that was hard to read. */
  fix: (fix: Fix, goesOn: boolean) => void;
  wish: (reading: Partial<Reading>) => void;
}

/** What was read on the pages of a PDF that are pictures; null for every other file. */
export function useScan(bridge: Bridge, row: Row | undefined, desk: Desk, change: React.Dispatch<Parameters<typeof act>[1]>): Scan | null {
  const [found, setFound] = useState<{ of: string; seen: Seen } | null>(null);
  const [read, setRead] = useState<{ of: string; done: number } | null>(null);
  const [place, setPlace] = useState(0);
  const [isScan, setScan] = useState(false);
  const [open, setOpen] = useState<At | null>(null);
  const isWanted = row !== undefined && becomesDocument(row, desk) && row.password === null;
  const path = isWanted ? row.file.path : undefined;
  const language = row?.reading.language ?? null;
  const key = `${path} ${language}`;

  useEffect(() => {
    if (path === undefined || found?.of === key) return undefined;
    let isHere = true;
    bridge.readScan(path, language, (done) => { if (isHere) setRead({ of: key, done }); }).then(
      (seen) => { if (isHere) setFound({ of: key, seen }); },
      () => undefined,
    );
    return () => {
      isHere = false;
      void bridge.leaveScan();
    };
  }, [bridge, path, key]);
  useEffect(() => { setPlace(0); setOpen(null); }, [path]);

  const isRead = found?.of === key;
  if (!isWanted || (isRead ? found.seen.pages.length === 0 : read?.of !== key)) return null;
  const { id, reading } = row;
  const wish = (part: Partial<Reading>) => change({ do: "read", id, reading: { ...reading, ...part } });
  const look = (at: At | null) => {
    const page = at && found ? found.seen.pages.findIndex((one) => one.page === at.page) : -1;
    if (page >= 0) setPlace(page);
    if (at) setScan(false);
    setOpen(at);
  };
  return {
    seen: isRead ? found.seen : null, read: read?.done ?? 0, place, isScan, open, look, wish,
    turn: (next) => { setPlace(next); setOpen(null); },
    show: (next) => { setScan(next); setOpen(null); },
    fix: (fix, goesOn) => {
      const fixes = withFix(reading.fixes, fix);
      wish({ fixes });
      if (goesOn) look(nextHard(found!.seen, fixes, fix));
    },
  };
}
