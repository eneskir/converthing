import { useEffect, useId, useRef, useState } from "react";

import type { Bridge, What } from "./bridge.ts";
import { useHasWrong } from "./drafts.ts";
import { purpose } from "./Endings.tsx";
import { added, canClean, canLimit, changed, type FolderRule, type FolderState, type Format, isReady, joins, targets } from "./folders.ts";
import "./folders.css";
import { Icon } from "./Icon.tsx";
import { LimitField } from "./LimitField.tsx";
import { lastPart } from "./path.ts";
import { Picker } from "./Picker.tsx";
import { SPARE, type Trace } from "./traces.ts";
import { useFolders } from "./useFolders.ts";
import { ending, language, plain, size, words } from "./words.ts";

/** So many endings stand in one row; the further ones share one button. */
const AT_HAND = 4;
const FAMILIES: What["family"][] = ["picture", "sound", "video", "document", "design", "archive"];
const OTHER = "other";

const list = (all: string[]) => new Intl.ListFormat(language, { type: "conjunction" }).format(all);
/** Every camera has an ending of its own. */
const kindOf = (kind: string) => (kind === "dng" ? "RAW" : ending(kind));
/** A long list of formats is told by its first ones. */
const LONG = 4;
const told = (kinds: string[]) => (kinds.length > LONG ? words.folders.more(kinds.slice(0, LONG - 1).map(kindOf).join(words.marks.comma), kinds.length - LONG + 1) : list(kinds.map(kindOf)));

function says(rule: FolderRule): string {
  if (!isReady(rule)) return words.folders.unready;
  const { kinds, to, under, untold } = rule;
  return [words.folders.becomes(told(kinds), ending(to!), kinds.length), under !== null && words.folders.atMost(size(under)), untold.length > 0 && words.folders.clean].filter(Boolean).join(words.marks.comma);
}

/** On the left the folders whose new files are converted by themselves, and on the right what happens to those of one. */
export function FoldersPage({ bridge }: { bridge: Bridge }) {
  const { formats, rules, states, problem, change } = useFolders(bridge);
  const [open, setOpen] = useState<number | null>(null);
  if (!formats || !rules) return <main className="page">{problem && <p className="failed" role="alert">{problem}</p>}</main>;
  const rule = rules.find(({ id }) => id === open) ?? rules[0];
  const { nothing, nothingMore, title, isOn, remove } = words.folders;
  const add = async () => {
    const folder = await bridge.chooseFolder();
    if (!folder) return;
    const next = added(rules, folder);
    change([...rules, next]);
    setOpen(next.id);
  };
  const set = (id: number, one: Partial<FolderRule>) => change(rules.map((old) => (old.id === id ? changed(old, one, formats) : old)));
  if (!rule) {
    return (
      <main className="page none-yet">
        <Icon shape="folder" large />
        <h1>{nothing}</h1>
        <p className="soft">{nothingMore}</p>
        <button type="button" className="go" onClick={() => void add()}>{words.addFolder}</button>
        {problem && <p className="failed" role="alert">{problem}</p>}
      </main>
    );
  }
  const takeOff = () => {
    const at = rules.indexOf(rule);
    change(rules.filter((one) => one !== rule));
    setOpen((rules[at + 1] ?? rules[at - 1])?.id ?? null);
  };
  return (
    <main className="files">
      <div className="left">
        <div className="sheet">
          <ul className="rows" aria-label={title}>
            {rules.map((one) => (
              <li key={one.id} className="row folder" data-open={one === rule || undefined} aria-current={one === rule || undefined} onClick={(event) => { if (!(event.target as HTMLElement).closest("input")) setOpen(one.id); }}>
                <Icon shape="folder" />
                <button type="button" className="what" onClick={() => setOpen(one.id)}>
                  <span className="name"><span className="stem" title={one.folder}>{lastPart(one.folder)}</span></span>
                  {states.some(({ id, isGone }) => id === one.id && isGone) ? <small className="failed">{words.folder.gone}</small> : <small>{says(one)}</small>}
                </button>
                <input type="checkbox" checked={one.isOn} aria-label={isOn(lastPart(one.folder))} onChange={(event) => set(one.id, { isOn: event.target.checked })} />
              </li>
            ))}
          </ul>
        </div>
        <div className="under">
          <button type="button" className="act" onClick={() => void add()}><Icon shape="plus" />{words.addFolder}</button>
          <button type="button" className="act clear" onClick={takeOff}>{remove}</button>
        </div>
      </div>
      <aside className="side" aria-label={lastPart(rule.folder)}>
        <Rule key={rule.id} bridge={bridge} rule={rule} state={states.find(({ id }) => id === rule.id)} formats={formats} problem={problem} set={(one) => set(rule.id, one)} />
      </aside>
    </main>
  );
}

interface RuleProps {
  bridge: Bridge;
  rule: FolderRule;
  state: FolderState | undefined;
  formats: Format[];
  problem: string | null;
  set: (change: Partial<FolderRule>) => void;
}

function Rule({ bridge, rule, state, formats, problem, set }: RuleProps) {
  const { folder, kinds, to, under, saveIn, isNamed } = rule;
  const { made, failed, ofThese, convertTo, saveInto, here, now } = words.folders;
  const isWrong = useHasWrong();
  const all = targets(kinds, formats);
  const [shown, further] = [all.slice(0, AT_HAND), all.slice(AT_HAND)];
  const isFurther = to !== null && further.includes(to);
  const family = formats.find((one) => one.ending === kinds[0])?.family ?? null;
  const place = async (choice: string | null) => {
    const path = choice === OTHER ? await bridge.chooseFolder() : null;
    if (path !== null || choice === null) set({ saveIn: path });
  };
  const isWorking = state?.isWorking ?? false;
  const waits = rule.isOn && isReady(rule) && state !== undefined && state.here > 0;
  return (
    <>
      <div className="says">
        <h1 title={folder}>{lastPart(folder)}</h1>
        <p className="soft" role="status">{made(state?.made ?? 0)}</p>
        {state && state.failed.length > 0 && <p className="failed" title={state.failed.join("\n")}>{failed(state.failed.length)}{words.marks.colon}{state.failed.slice(0, 2).join(words.marks.comma)}{state.failed.length > 2 && " …"}</p>}
        {problem && <p className="failed" role="alert">{problem}</p>}
        <h2>{ofThese}</h2>
        <Kinds kinds={kinds} formats={formats} change={(next) => set({ kinds: next })} />
        {to !== null && (
          <>
            <h2>{convertTo}</h2>
            <div className="kinds" data-changed>
              <div className="joined">
                {shown.map((kind) => <button key={kind} type="button" aria-pressed={kind === to} onClick={() => set({ to: kind })}>{ending(kind)}</button>)}
              </div>
              {further.length > 0 && (
                <div className="line">
                  <span>{words.moreKinds}</span>
                  <Picker
                    label={isFurther ? `${words.moreKinds}${words.marks.colon}${ending(to)}` : words.moreKinds} shown={isFurther ? ending(to) : words.pickOne} look={isFurther ? "pick more mark" : "pick more"} current={isFurther ? to : undefined} isChanged isDisabled={false}
                    choices={further.map((kind) => ({ ending: kind, told: plain(kind), note: purpose(kind, family) }))} choose={(kind) => set({ to: kind })}
                  />
                </div>
              )}
            </div>
            {canLimit(rule, formats) && (
              <div className="line">
                <span>{words.howBig}</span>
                <LimitField label={words.howBig} under={under} isDisabled={false} change={(next) => set({ under: next })} />
              </div>
            )}
            {canClean(rule, formats) && <Hidden untold={rule.untold} change={(untold) => set({ untold })} />}
            <div className="line">
              <span>{saveInto}</span>
              <Picker
                label={`${saveInto}${words.marks.colon}${lastPart(saveIn ?? folder)}`} shown={lastPart(saveIn ?? folder)} look="pick more" current={saveIn === null ? null : OTHER} isChanged={false} isDisabled={false}
                choices={[{ ending: null, told: lastPart(folder) }, { ending: OTHER, told: words.otherPlace }]} choose={(choice) => void place(choice)}
              />
            </div>
            <label className="tick"><input type="checkbox" checked={isNamed} onChange={(event) => set({ isNamed: event.target.checked })} />{words.naming.title}</label>
          </>
        )}
      </div>
      {(waits || isWorking) && (
        <div className="out">
          {waits && <p className="soft" role="status">{here(state.here, told(kinds))}</p>}
          <button type="button" className="go" disabled={isWrong} onClick={(event) => { if (event.detail < 2) void (isWorking ? bridge.stopThere() : bridge.convertThere(rule.id)); }}>{isWorking ? words.stop : now}</button>
        </div>
      )}
    </>
  );
}

/** A button that opens all formats, of which several can be chosen. */
function Kinds({ kinds, formats, change }: { kinds: string[]; formats: Format[]; change: (kinds: string[]) => void }) {
  const id = useId();
  const box = useRef<HTMLDivElement>(null);
  const shown = kinds.length === 0 ? words.pickOne : kinds.map(kindOf).join(words.marks.comma);
  const { ofThese, families } = words.folders;
  // Nothing can be told of a folder before its formats are known.
  useEffect(() => { if (kinds.length === 0) box.current!.showPopover(); }, []);
  return (
    <>
      <button type="button" className={kinds.length === 0 ? "pick" : "pick chosen"} popoverTarget={id} aria-label={`${ofThese}${words.marks.colon}${shown}`}><span>{shown}</span><Icon shape="down" /></button>
      <div id={id} ref={box} popover="auto" className="traces formats">
        {FAMILIES.map((family) => {
          const own = formats.filter((format) => format.family === family);
          return own.length > 0 && (
            <fieldset key={family}>
              <legend>{families[family]}</legend>
              {own.map(({ ending: kind }) => (
                <label key={kind}>
                  <input type="checkbox" checked={kinds.includes(kind)} disabled={!joins(kinds, kind, formats)} onChange={(event) => change(event.target.checked ? [...kinds, kind] : kinds.filter((one) => one !== kind))} />{kindOf(kind)}
                </label>
              ))}
            </fieldset>
          );
        })}
      </div>
    </>
  );
}

/** What the results are not to tell beside what they show. */
function Hidden({ untold, change }: { untold: Trace[]; change: (untold: Trace[]) => void }) {
  const id = useId();
  const { title, gone, groups, names, all, noneOfThem } = words.traces;
  const shown = untold.length > 0 ? gone(untold.length) : words.folders.keep;
  const without = (traces: readonly Trace[]) => untold.filter((one) => !traces.includes(one));
  return (
    <div className="line">
      <span>{title}</span>
      <button type="button" className={untold.length > 0 ? "box mark" : "box"} aria-label={`${title}${words.marks.colon}${shown}`} popoverTarget={id}>{shown}</button>
      <div id={id} popover="auto" className="traces">
        {(["personal", "making"] as const).map((group) => {
          const own: readonly Trace[] = SPARE[group];
          const areAll = own.every((trace) => untold.includes(trace));
          return (
            <fieldset key={group}>
              <legend>{groups[group]}</legend>
              <button type="button" className="link" onClick={() => change(areAll ? without(own) : [...without(own), ...own])}>{areAll ? noneOfThem : all}</button>
              {own.map((trace) => (
                <label key={trace}>
                  <input type="checkbox" checked={untold.includes(trace)} onChange={(event) => change(event.target.checked ? [...untold, trace] : without([trace]))} /><b>{names[trace]}</b>
                </label>
              ))}
            </fieldset>
          );
        })}
      </div>
    </div>
  );
}
