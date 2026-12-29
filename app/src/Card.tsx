import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import type { Bridge, CardFailure, CardNews, Loss, Slip } from "./bridge.ts";
import { Icon } from "./Icon.tsx";
import { summary } from "./Losses.tsx";
import { lastPart } from "./path.ts";
import { ending, size, words } from "./words.ts";

/** The small window for work that was asked for without the large one. */
export function Card({ bridge }: { bridge: Bridge }) {
  const [news, setNews] = useState<CardNews | null>(null);
  const [lost, setLost] = useState<string[]>([]);
  const whole = useRef<HTMLElement>(null);
  const load = useCallback(() => void bridge.card.news().then(setNews), [bridge]);
  useEffect(() => {
    load();
    return bridge.card.onNews(load);
  }, [bridge, load]);
  useEffect(() => {
    const leave = (event: KeyboardEvent) => { if (event.key === "Escape") void bridge.card.close(); };
    addEventListener("keydown", leave);
    return () => removeEventListener("keydown", leave);
  }, [bridge]);
  const isThere = news !== null;
  useLayoutEffect(() => {
    if (!isThere) return;
    const fit = () => void bridge.card.fit(Math.ceil(whole.current!.getBoundingClientRect().height));
    // A window that is not shown yet draws nothing, and then the watcher is silent.
    void document.fonts.ready.then(fit);
    const watcher = new ResizeObserver(fit);
    watcher.observe(whole.current!);
    return () => watcher.disconnect();
  }, [bridge, isThere]);
  if (!news) return null;

  const mend = (slip: Slip, meant: string | null) =>
    // A file that could not be converted has its old name again, so it is no slip any more.
    bridge.mend(slip.new, meant).catch(() => setLost((others) => [...others, lastPart(slip.old)])).finally(load);
  const { isWorking, failed, changed, light, slips, made } = news;
  const isOver = !isWorking && failed.length + changed.length > 0;
  return (
    <main ref={whole} className="card" data-tauri-drag-region="deep">
      <button type="button" className="shut" aria-label={words.close} onClick={() => void bridge.card.close()}>
        <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M0.5 0.5l9 9M9.5 0.5l-9 9" /></svg>
      </button>
      {isWorking && <Working bridge={bridge} news={news} />}
      {isOver && (
        <section>
          <h1>{words.outcome(made, failed.length)}</h1>
          <ul data-tauri-drag-region="false">
            {failed.map((one) => <FailedLine key={one.path} failed={one} />)}
            {changed.map((one) => <ChangedLine key={one.path} {...one} open={() => void bridge.card.open(one.path)} />)}
          </ul>
          <div className="ends">
            {made > 0 ? <button type="button" className="act" onClick={() => void bridge.card.reveal()}><Icon shape="folder" />{failed.length > 0 ? words.shownReady : words.shownAll(made)}</button> : <span />}
            {failed.some(({ again }) => again) && <button type="button" className="go" onClick={() => void bridge.card.again()}>{words.again}</button>}
          </div>
        </section>
      )}
      {!isWorking && made === 0 && light.files.length > 0 && (
        <section>
          <h1 title={light.files[0]}>{light.files.length === 1 ? lastPart(light.files[0]!) : words.files(light.files.length)}</h1>
          <p className="soft">{words.isLight(size(light.under))}</p>
        </section>
      )}
      {slips.map((slip) => <SlipPart key={slip.new} slip={slip} mend={(meant) => mend(slip, meant)} />)}
      {lost.map((name) => <section key={name}><p className="failed" role="alert">{name}{words.marks.colon}{words.notMended}</p></section>)}
    </main>
  );
}

function Working({ bridge, news: { all, done, share, now } }: { bridge: Bridge; news: CardNews }) {
  const name = now ? lastPart(now) : "";
  return (
    <section>
      <h1 title={all === 1 ? name : undefined}>{all === 1 ? name : words.ofFiles(done, all)}</h1>
      {all > 1 && <p className="soft" title={name}>{name || " "}</p>}
      <progress max={1} value={share} aria-label={words.ofFiles(done, all)} />
      <button type="button" className="act" onClick={() => void bridge.card.stop()}>{words.stop}</button>
    </section>
  );
}

function FailedLine({ failed: { path, why } }: { failed: CardFailure }) {
  return (
    <li>
      <b title={path}>{lastPart(path)}</b>
      <p className="failed">{words.why[why.word]}{why.bytes !== null && `${words.marks.stop}${words.needs(size(why.bytes))}`}</p>
    </li>
  );
}

function ChangedLine({ path, losses, open }: { path: string; losses: Loss[]; open: () => void }) {
  return (
    <li className="changed">
      <b title={path}>{lastPart(path)}</b>
      <p>{summary(losses).told}</p>
      <button type="button" className="act" onClick={open}>{words.openIt}</button>
    </li>
  );
}

/** A name with a slip, and the ways to put it right. */
function SlipPart({ slip, mend }: { slip: Slip; mend: (meant: string | null) => Promise<void> }) {
  const [isBusy, setBusy] = useState(false);
  const [name, wrong] = [lastPart(slip.new).replace(/[^.]*$/, ""), slip.new.split(".").at(-1)!];
  const act = (meant: string | null) => {
    setBusy(true);
    void mend(meant).then(() => setBusy(false));
  };
  return (
    <section>
      <h1 title={slip.new}><s>{lastPart(slip.old)}</s> <span className="stem">{name}</span><span className="wrong">{wrong}</span></h1>
      <p className="soft">{words.noSuchEnding(wrong)}</p>
      <div className="choices">
        <div className="joined">
          {slip.meant.map((meant) => <button key={meant} type="button" className="box" disabled={isBusy} onClick={() => act(meant)}>{words.changeTo(ending(meant))}</button>)}
        </div>
        <button type="button" className="act" disabled={isBusy} onClick={() => act(null)}>{words.oldName}</button>
      </div>
    </section>
  );
}
