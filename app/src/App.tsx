import { useCallback, useEffect, useMemo, useReducer, useRef, useState } from "react";

import { actBook, EMPTY_BOOK } from "./book.ts";
import { BookPage } from "./BookPage.tsx";
import type { Bridge, News, Settings, Slip, Why } from "./bridge.ts";
import { Drafts } from "./drafts.ts";
import { Files } from "./Files.tsx";
import { FoldersPage } from "./FoldersPage.tsx";
import { History } from "./History.tsx";
import { NamingPage } from "./NamingPage.tsx";
import { act, asked, canBeBound, EMPTY, ready, type Row } from "./rows.ts";
import { NONE, part } from "./selection.ts";
import { type Problem, SettingsPage } from "./SettingsPage.tsx";
import { SlidesPage } from "./SlidesPage.tsx";
import { Start } from "./Start.tsx";
import { type Page, TitleBar } from "./TitleBar.tsx";
import { HidingPage } from "./HidingPage.tsx";
import { useHiding } from "./useHiding.ts";
import { useNaming } from "./useNaming.ts";
import { useLooks } from "./useLooks.ts";
import { useSlides } from "./useSlides.ts";
import { look, speak, words } from "./words.ts";

export function App({ bridge, first }: { bridge: Bridge; first: Settings }) {
  const [desk, change] = useReducer(act, { ...EMPTY, folder: first.saveIn });
  const [book, changeBook] = useReducer(actBook, EMPTY_BOOK);
  const [isBook, setBook] = useState(false);
  const slides = useSlides(bridge, desk);
  const hiding = useHiding(bridge, desk);
  const naming = useNaming(bridge, desk, change);
  const [choice, setChoice] = useState(NONE);
  /** Rows that stay out of the one PDF, because others were chosen for it. */
  const [aside, setAside] = useState<number[]>([]);
  const bound = useMemo(() => part(desk, desk.rows.map((row) => row.id).filter((id) => !aside.includes(id))).rows, [desk.rows, aside]);
  const [isOver, setOver] = useState(false);
  const [page, turn] = useState<Page>("files");
  const [settings, setSettings] = useState(first);
  const [problem, setProblem] = useState<Problem | null>(null);
  const [wrong, setWrong] = useState(0);
  const drafts = useMemo(() => ({ wrong, tell: (by: 1 | -1) => setWrong((before) => before + by) }), [wrong]);
  const [slips, setSlips] = useState<Slip[]>([]);
  const newest = useRef(0);
  /** The settings as they were last written. */
  const written = useRef(first);
  const saving = useRef<Promise<unknown>>(Promise.resolve());

  const add = useCallback(async (paths: string[], wantsTraces = false) => {
    if (paths.length === 0) return;
    change({ do: "add", files: await bridge.files(paths), wantsTraces });
    turn("files");
  }, [bridge]);

  useEffect(() => bridge.onDrop(setOver, (paths) => { setOver(false); void add(paths); }), [bridge, add]);

  useEffect(() => bridge.onGiven((paths, wantsTraces) => void add(paths, wantsTraces)), [bridge, add]);

  const loadSlips = useCallback(() => void bridge.slips().then(setSlips, () => undefined), [bridge]);
  useEffect(() => {
    loadSlips();
    return bridge.onChanged(loadSlips);
  }, [bridge, loadSlips]);

  useLooks(bridge, desk, change);

  const convert = async (rows: Row[]) => {
    change({ do: "begin", ids: rows.map((row) => row.id) });
    let ends: News[] = [];
    try {
      ends = await bridge.convert(asked(rows, desk, words.looks), (news) => change({ do: "news", news }));
    } finally {
      change({ do: "over", ends });
    }
  };

  const show = (now: Settings, before: Settings) => {
    speak(now.language);
    look(now.theme);
    if (now.saveIn !== before.saveIn) change({ do: "saveIn", folder: now.saveIn });
    setSettings(now);
  };
  const set = async (wanted: Settings) => {
    const of = (Object.keys(wanted) as (keyof Settings)[]).find((one) => wanted[one] !== settings[one]) ?? "watches";
    show(wanted, settings);
    setProblem(null);
    // One after the other, and only the answer to the newest counts.
    const mine = (newest.current += 1);
    const answer = saving.current.then(() => bridge.changeSettings(wanted));
    saving.current = answer.catch(() => undefined);
    await answer.then((saved) => {
      written.current = saved;
      if (mine === newest.current) setSettings(saved);
    }, (why: unknown) => {
      setProblem({ of, why: String(why) });
      if (mine === newest.current) show(written.current, wanted);
    });
  };

  const leaveOut = (row: Row, layers: string[]) => {
    change({ do: "without", id: row.id, layers });
    void convert([{ ...row, without: layers, state: { is: "waiting" } }]);
  };

  const toPages = (ids?: number[], isReadable = false) => {
    const out = ids ? desk.rows.map(({ id }) => id).filter((id) => !ids.includes(id)) : [];
    setAside(out);
    // Pages of files that left the list go before anything is drawn. Somebody who took all pages out begins anew.
    changeBook({ do: "keep", rows: book.leaves.length === 0 ? [] : desk.rows.map(({ id }) => id).filter((id) => !out.includes(id)) });
    if (isReadable) changeBook({ do: "searchable", is: true });
    setBook(true);
  };
  const isBinding = book.state.is === "working";
  const uncounted = useMemo(() => bound.filter((row) => canBeBound(row) && !book.known.includes(row.id)), [bound, book.known]);
  useEffect(() => {
    if (!isBook || isBinding) return undefined;
    if (uncounted.length === 0) return undefined;
    let isLatest = true;
    const count = ({ id, file: { path } }: Row) => bridge.pages(path).then((pages) => ({ row: id, count: pages, why: null }), (why: Why) => ({ row: id, count: 0, why }));
    void Promise.all(uncounted.map(count)).then((files) => { if (isLatest) changeBook({ do: "come", files }); });
    return () => { isLatest = false; };
  }, [bridge, uncounted, isBook, isBinding]);

  const bind = async () => {
    changeBook({ do: "begin" });
    const files = new Map(desk.rows.map(({ id, file }) => [id, file]));
    const pages = book.leaves.map(({ row, number, turns, asItIs }) => ({ file: files.get(row)!.path, number, turns, straighten: book.straightens && !asItIs }));
    const name = book.name?.trim() || files.get(book.leaves[0]!.row)!.name;
    const end = await bridge.bind({ pages, ending: book.ending, name, folder: desk.folder, under: book.under, searchable: book.searchable }, (news) => { if (news.is === "working") changeBook({ do: "news", news }); })
      .catch((why: unknown): News => ({ is: "failed", place: pages.length, why: { word: "disk", bytes: null, detail: String(why) } }));
    changeBook({ do: "news", news: end });
  };

  const choose = async () => add(await bridge.chooseFiles());
  return (
    <Drafts value={drafts}>
      <TitleBar bridge={bridge} page={page} hasSlips={slips.length > 0} turn={turn} />
      {page === "folders" && <FoldersPage bridge={bridge} />}
      {page === "history" && <History bridge={bridge} slips={slips} loadSlips={loadSlips} />}
      {page === "settings" && <SettingsPage bridge={bridge} settings={settings} change={set} problem={problem} />}
      {page === "files" && desk.rows.length === 0 && <Start choose={choose} before={desk.before?.rows.length ?? 0} bringBack={() => change({ do: "bringBack" })} />}
      {page === "files" && desk.rows.length > 0 && isBook && <BookPage bridge={bridge} desk={{ ...desk, rows: bound }} change={change} book={book} changeBook={changeBook} isReading={!isBinding && uncounted.length > 0} choose={choose} bind={() => void bind()} back={() => setBook(false)} />}
      {page === "files" && desk.rows.length > 0 && slides.isOpen && <SlidesPage bridge={bridge} desk={desk} change={change} slides={slides} choose={choose} />}
      {page === "files" && desk.rows.length > 0 && !isBook && !slides.isOpen && !hiding.row && !naming.isOpen && <Files bridge={bridge} desk={desk} choice={choice} setChoice={setChoice} change={change} choose={choose} convert={(rows) => void convert(rows)} leaveOut={leaveOut} toPages={toPages} toSlides={slides.open} toNames={naming.open} toHiding={hiding.open} />}
      {page === "files" && naming.isOpen && <NamingPage rows={naming.rows} naming={naming.naming} unread={naming.unread} change={naming.change} choose={choose} rename={naming.rename} back={naming.close} />}
      {page === "files" && hiding.row && <HidingPage bridge={bridge} desk={desk} row={hiding.row} change={change} hiding={hiding.hiding} changeHiding={hiding.change} read={hiding.read} make={hiding.make} back={hiding.close} />}
      {isOver && <div className="over"><span>{desk.rows.length === 0 ? words.drop : words.dropMore}</span></div>}
    </Drafts>
  );
}
