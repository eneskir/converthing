import { useEffect, useState } from "react";

import type { Bridge } from "./bridge.ts";
import { words } from "./words.ts";

export type Page = "files" | "folders" | "history" | "settings";

interface Props {
  bridge: Bridge;
  page: Page;
  /** Whether a file with a wrong ending waits in the history. */
  hasSlips: boolean;
  turn: (page: Page) => void;
}

export function TitleBar({ bridge, page, hasSlips, turn }: Props) {
  const [isLarge, setLarge] = useState(false);
  const [isAway, setAway] = useState(false);
  useEffect(() => bridge.onMaximized(setLarge), [bridge]);
  useEffect(() => {
    const [leave, come] = [() => setAway(true), () => setAway(false)];
    addEventListener("blur", leave);
    addEventListener("focus", come);
    return () => { removeEventListener("blur", leave); removeEventListener("focus", come); };
  }, []);
  const size = isLarge ? ([words.restore, "M.5 2.5h7v7h-7zM2.5 2.5v-2h7v7h-2"] as const) : ([words.maximize, "M.5.5h9v9h-9z"] as const);
  const pages = [["files", words.theFiles], ["folders", words.folders.title], ["history", words.history], ["settings", words.settings]] as const;
  const buttons = [
    [words.minimize, bridge.minimize, "M0 5.5h10"],
    [size[0], bridge.maximize, size[1]],
    [words.close, bridge.close, "M.5.5l9 9M9.5.5l-9 9"],
  ] as const;
  return (
    <header className={isAway ? "bar away" : "bar"} data-tauri-drag-region>
      <nav>
        {pages.map(([name, told]) => <button key={name} type="button" aria-current={page === name && "page"} onClick={() => turn(name)}>{told}{name === "history" && hasSlips && <i className="dot" role="img" aria-label={words.wrongEnding} title={words.wrongEnding} />}</button>)}
      </nav>
      <span className="buttons">
        {buttons.map(([name, act, path]) => (
          <button key={name} type="button" tabIndex={-1} aria-label={name} title={name} onClick={act}>
            <svg viewBox="0 0 10 10" aria-hidden="true"><path d={path} /></svg>
          </button>
        ))}
      </span>
    </header>
  );
}
