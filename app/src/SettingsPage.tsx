import { About } from "./About.tsx";
import type { Bridge, Settings } from "./bridge.ts";
import { Icon } from "./Icon.tsx";
import { SPARE, type Trace } from "./traces.ts";
import { LANGUAGES, size, words } from "./words.ts";
import type { Language } from "./words.ts";

interface Props {
  bridge: Bridge;
  settings: Settings;
  change: (settings: Settings) => void;
  problem: Problem | null;
}

/** What could not be written, and why. */
export interface Problem {
  of: keyof Settings;
  why: string;
}

interface RadioProps<T extends string> {
  name: string;
  title: string;
  /** Null stands for what Windows has. */
  chosen: T | null;
  choices: Record<T, string>;
  choose: (choice: T | null) => void;
}

function Radios<T extends string>({ name, title, chosen, choices, choose }: RadioProps<T>) {
  const all: [T | null, string][] = [[null, words.asWindows], ...(Object.entries(choices) as [T, string][])];
  return (
    <section>
      <h2 id={name}>{title}</h2>
      <div role="radiogroup" aria-labelledby={name} className="radios">
        {all.map(([choice, told]) => (
          <label key={choice ?? "windows"}><input type="radio" name={name} checked={chosen === choice} onChange={() => choose(choice)} />{told}</label>
        ))}
      </div>
    </section>
  );
}

export function SettingsPage({ bridge, settings, change, problem }: Props) {
  const { watches, folders, language, theme, saveIn, untold, keptFor, kept, keptIn, startup, edge } = settings;
  const trouble = (...of: (keyof Settings)[]) => problem && of.includes(problem.of) && <p className="failed" role="alert">{problem.why}</p>;
  const isOut = (trace: Trace, isGone: boolean) => change({ ...settings, untold: isGone ? [...untold, trace] : untold.filter((other) => other !== trace) });
  const add = async () => {
    const path = await bridge.chooseFolder();
    if (path && !folders.some((folder) => folder.path === path)) change({ ...settings, folders: [...folders, { path, state: "fine" }] });
  };
  const place = async () => {
    const path = await bridge.chooseFolder();
    if (path) change({ ...settings, saveIn: path });
  };
  return (
    <main className="page settings">
      <h1 className="unseen">{words.settings}</h1>
      <Radios name="theme" title={words.theme} chosen={theme} choices={words.themes} choose={(next) => change({ ...settings, theme: next })} />
      {trouble("theme")}
      <section>
        <h2 id="language">{words.language}</h2>
        <select aria-labelledby="language" value={language ?? ""} onChange={(event) => change({ ...settings, language: (event.target.value || null) as Language | null })}>
          <option value="">{words.asWindows}</option>
          {Object.entries(LANGUAGES).map(([name, told]) => <option key={name} value={name} lang={name}>{told}</option>)}
        </select>
        {trouble("language")}
      </section>
      <section>
        <h2>{words.usualPlace}</h2>
        <p className="place">
          <Icon shape="folder" /><span>{saveIn ?? words.besideLong}</span>
          <button type="button" className="act" onClick={() => void place()}>{words.otherPlace}</button>
          {saveIn !== null && <button type="button" className="act" onClick={() => change({ ...settings, saveIn: null })}>{words.besideLong}</button>}
        </p>
        {trouble("saveIn")}
      </section>
      <section>
        <h2>{words.renaming}</h2>
        <div>
          <label className="switch">
            <input type="checkbox" checked={watches} onChange={(event) => change({ ...settings, watches: event.target.checked })} />
            <span><b>{words.watch}</b><small>{words.watchMore}{watches && startup && startup !== "off" && ` ${words.startup[startup]}`}</small></span>
          </label>
          {trouble("watches", "folders", "untold")}
          <div className="folders" data-off={!watches || undefined}>
            <h3>{words.watched}</h3>
            <ul>
              {folders.map(({ path, state }) => (
                <li key={path}>
                  <span>{path}{state !== "fine" && <small className="failed">{words.folder[state]}</small>}</span>
                  <button type="button" className="square" aria-label={words.notWatched(path)} title={words.takeOff} onClick={() => change({ ...settings, folders: folders.filter((folder) => folder.path !== path) })}><Icon shape="remove" /></button>
                </li>
              ))}
            </ul>
            <button type="button" className="act" onClick={() => void add()}><Icon shape="plus" />{words.addFolder}</button>
          </div>
          <label className="switch">
            <input type="checkbox" checked={untold.length > 0} onChange={(event) => change({ ...settings, untold: event.target.checked ? [...SPARE.personal] : [] })} />
            <span><b>{words.usualTraces}</b><small>{words.usualTracesMore}</small></span>
          </label>
          {untold.length > 0 && (
            <div className="spare">
              {(["personal", "making"] as const).map((group) => (
                <fieldset key={group}>
                  <legend>{words.traces.groups[group]}</legend>
                  {SPARE[group].map((trace) => (
                    <label key={trace}><input type="checkbox" checked={untold.includes(trace)} onChange={(event) => isOut(trace, event.target.checked)} />{words.traces.names[trace]}</label>
                  ))}
                </fieldset>
              ))}
            </div>
          )}
        </div>
      </section>
      <section>
        <h2>{words.edge.title}</h2>
        <div>
          <label className="switch">
            <input type="checkbox" checked={edge} onChange={(event) => change({ ...settings, edge: event.target.checked })} />
            <span><b>{words.edge.wish}</b><small>{words.edge.more}{edge && startup && startup !== "off" && ` ${words.startup[startup]}`}</small></span>
          </label>
          {trouble("edge")}
        </div>
      </section>
      <section>
        <h2 id="kept">{words.kept.title}</h2>
        <div>
          <select aria-labelledby="kept" value={keptFor ?? ""} onChange={(event) => change({ ...settings, keptFor: Number(event.target.value) || null })}>
            <option value="">{words.kept.always}</option>
            {[30, 90, 365].map((days) => <option key={days} value={days}>{words.kept.days(days)}</option>)}
          </select>
          {trouble("keptFor")}
          <small>{keptFor === null ? words.kept.why : words.kept.then}{kept > 0 && ` ${words.kept.now(size(kept))}`}</small>
          {kept > 0 && <button type="button" className="act" title={keptIn} onClick={() => void bridge.reveal([keptIn])}><Icon shape="folder" />{words.kept.show}</button>}
        </div>
      </section>
      <About bridge={bridge} />
    </main>
  );
}
