import { useCallback, useEffect, useRef, useState } from "react";

import type { Bridge } from "./bridge.ts";
import type { FolderRule, FolderState, Format } from "./folders.ts";

/** The rules as they stand here, and what became of each. */
export function useFolders(bridge: Bridge) {
  const [formats, setFormats] = useState<Format[] | null>(null);
  const [rules, setRules] = useState<FolderRule[] | null>(null);
  const [states, setStates] = useState<FolderState[]>([]);
  const [problem, setProblem] = useState<string | null>(null);
  const saving = useRef<Promise<unknown>>(Promise.resolve());
  const newest = useRef(0);

  const load = useCallback(async () => {
    const mine = newest.current;
    const now = await bridge.folders();
    // What was changed here meanwhile is newer than the answer.
    if (mine !== newest.current) return;
    setRules(now.rules);
    setStates(now.states);
  }, [bridge]);

  useEffect(() => {
    const tell = (why: unknown) => setProblem(String(why));
    void bridge.formats().then(setFormats).then(load).catch(tell);
    return bridge.onTended(() => void load().catch(tell));
  }, [bridge, load]);

  const change = (wanted: FolderRule[]) => {
    const mine = (newest.current += 1);
    setRules(wanted);
    setProblem(null);
    // One after the other, and only the answer to the newest counts.
    const answer = saving.current.then(() => bridge.changeFolders(wanted));
    saving.current = answer.catch(() => undefined);
    void answer.then((now) => {
      if (mine !== newest.current) return;
      setRules(now.rules);
      setStates(now.states);
    }, (why: unknown) => setProblem(String(why)));
  };

  return { formats, rules, states, problem, change };
}
