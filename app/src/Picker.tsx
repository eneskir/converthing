import { useId, useRef, useState } from "react";

import { find } from "./finding.ts";
import { Icon } from "./Icon.tsx";
import { language, words } from "./words.ts";

/** An ending to choose; null leaves the files as they are. */
export interface Choice {
  ending: string | null;
  told: string;
  note?: string;
  /** Other words by which it is found. */
  also?: string;
  /** Does something else than to choose an ending. */
  act?: () => void;
}

interface Props {
  label: string;
  shown: string;
  look: string;
  /** Undefined when the files differ. */
  current: string | null | undefined;
  choices: Choice[];
  isChanged: boolean;
  isDisabled: boolean;
  tabIndex?: number;
  /** What is found only by typing, beside the choices; with it there is a field to type in. */
  hidden?: Choice[];
  /** Stands above the choices. */
  above?: React.ReactNode;
  onOpen?: () => void;
  choose: (ending: string | null) => void;
}

/** Signs of a name that need more room than an ending. */
const LONG = 8;

/** A button that opens the endings to choose from. */
export function Picker({ label, shown, look, current, choices, isChanged, isDisabled, tabIndex, hidden, above, onOpen, choose }: Props) {
  const id = useId();
  const list = useRef<HTMLDivElement>(null);
  const [typed, setTyped] = useState("");
  const { found, unknown } = find(typed, typed.trim() && hidden ? [...hidden, ...choices] : choices, language);
  const anchor = `--${CSS.escape(id)}`;
  const move = (event: React.KeyboardEvent) => {
    const items = [...list.current!.querySelectorAll("button")];
    if (event.target instanceof HTMLInputElement && event.target.type === "search") {
      // It leads to what was found and does not choose it, for nobody has seen yet what that is.
      if (event.key !== "Enter" && event.key !== "ArrowDown") return;
      event.preventDefault();
      items[0]?.focus();
      return;
    }
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    if (hidden && at === 0 && event.key === "ArrowUp") {
      event.preventDefault();
      list.current!.querySelector("input")!.focus();
      return;
    }
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: items.length - 1 }[event.key];
    const typed = event.key.length === 1 ? items.findIndex((item, place) => place > at && item.dataset.ending!.startsWith(event.key.toLowerCase())) : -1;
    const next = to ?? (typed >= 0 ? typed : undefined);
    if (next === undefined) return;
    event.preventDefault();
    items[(next + items.length) % items.length]?.focus();
  };
  return (
    <>
      <button type="button" className={look} popoverTarget={id} disabled={isDisabled} tabIndex={tabIndex} aria-label={label} style={{ anchorName: anchor } as React.CSSProperties}>
        {shown}<Icon shape="down" />
      </button>
      <div
        id={id} ref={list} popover="auto" className="endings" data-changed={isChanged || undefined} data-long={found.some(({ told, note, act }) => !act && note && told.length > LONG) || undefined} onKeyDown={move} style={{ positionAnchor: anchor } as React.CSSProperties}
        onBeforeToggle={(event) => { if (event.newState === "open") { setTyped(""); onOpen?.(); } }}
        onToggle={(event) => { if (event.newState === "open") list.current!.querySelector<HTMLElement>(hidden ? "input" : "[aria-current=true], button")?.focus(); }}
      >
        {above}
        {hidden && <input type="search" value={typed} spellCheck={false} autoComplete="off" placeholder={words.findJob} aria-label={words.findJob} onChange={(event) => setTyped(event.target.value)} />}
        {hidden && <p role="status">{unknown.length > 0 && words.noJob(unknown.join(" "))}</p>}
        {found.map(({ ending, told, note, act }) => (
          <button key={told} type="button" data-ending={ending ?? ""} data-wide={!note || undefined} data-job={act ? true : undefined} aria-current={!act && ending === current} onClick={() => { if (act) act(); else choose(ending); list.current!.hidePopover(); }}>
            <b>{told}</b>{note && <span>{note}</span>}
          </button>
        ))}
      </div>
    </>
  );
}
