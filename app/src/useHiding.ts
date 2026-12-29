import { useEffect, useReducer, useState } from "react";

import type { Bridge, News, Why } from "./bridge.ts";
import { actHiding, EMPTY_HIDING, places, tellsName } from "./hiding.ts";
import type { Desk } from "./rows.ts";
import { words } from "./words.ts";

/** So long somebody pauses before a word is looked for, in milliseconds. */
const PAUSE = 200;

/** The file on which text is blacked out. What was marked goes when its page is closed. */
export function useHiding(bridge: Bridge, { rows, folder }: Desk) {
  const [hiding, change] = useReducer(actHiding, EMPTY_HIDING);
  const [id, setId] = useState<number | null>(null);
  const [read, setRead] = useState(0);
  const row = rows.find((one) => one.id === id) ?? null;
  const path = row?.file.path;

  useEffect(() => {
    if (path === undefined) return undefined;
    let isHere = true;
    change({ do: "open" });
    setRead(0);
    bridge.findPrivate(path, (done) => { if (isHere) setRead(done); }).then(
      (found) => { if (isHere) change({ do: "found", ...found }); },
      (why: Why) => { if (isHere) change({ do: "news", news: { is: "failed", place: 0, why } }); },
    );
    return () => {
      isHere = false;
      void bridge.leavePrivate();
    };
  }, [bridge, path]);

  const isRead = hiding.marks !== null;
  const text = hiding.typed.isPlaced ? "" : hiding.typed.text;
  /** Added before they were looked for. */
  const next = hiding.words.find((one) => !one.isPlaced)?.text;
  useEffect(() => {
    const wanted = next ?? text;
    if (path === undefined || !isRead || wanted === "") return undefined;
    let isHere = true;
    const wait = setTimeout(() => void bridge.findWords(path, wanted).then((marks) => { if (isHere) change({ do: "placed", text: wanted, marks }); }), next === undefined ? PAUSE : 0);
    return () => { isHere = false; clearTimeout(wait); };
  }, [bridge, path, isRead, text, next]);

  const make = async () => {
    if (!row) return;
    change({ do: "begin" });
    const failed = (why: unknown): News => ({ is: "failed", place: 0, why: { word: "disk", bytes: null, detail: String(why) } });
    const save = async () => {
      // What was typed a moment ago may not have been looked for yet.
      const place = async (one: typeof hiding.typed) => ({ ...one, marks: one.text.trim() === "" ? [] : await bridge.findWords(row.file.path, one.text) });
      const [typed, ...others] = await Promise.all([hiding.typed, ...hiding.words].map(place));
      const whole = { ...hiding, typed: typed!, words: others };
      if (typed!.text !== "") change({ do: "placed", text: typed!.text, marks: typed!.marks });
      const name = words.hiding.named(tellsName(whole, row.file.name) ? words.hiding.plainName : row.file.name);
      return bridge.hide({ path: row.file.path, places: places(whole), name, folder }, (news) => { if (news.is === "working") change({ do: "news", news }); });
    };
    change({ do: "news", news: await save().catch(failed) });
  };

  return { hiding, change, row, read, open: setId, close: () => setId(null), make: () => void make() };
}
