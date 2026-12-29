import { useEffect, useReducer, useState } from "react";

import type { Bridge } from "./bridge.ts";
import { actNaming, EMPTY_NAMING, renames } from "./naming.ts";
import type { act, Desk } from "./rows.ts";

/** The files that get their names from what is in them. What was found goes when the page is closed. */
export function useNaming(bridge: Bridge, desk: Desk, changeDesk: React.Dispatch<Parameters<typeof act>[1]>) {
  const [naming, change] = useReducer(actNaming, EMPTY_NAMING);
  const [isOpen, setOpen] = useState(false);
  const rows = isOpen ? desk.rows.filter(({ file }) => !naming.out.includes(file.path)) : [];
  const files = rows.map(({ file }) => file);
  const unread = files.map(({ path }) => path).filter((path) => !(path in naming.found));
  const next = unread[0];

  // One request holds all that are still to be read, so that no two of them get one name.
  useEffect(() => {
    if (next === undefined) return undefined;
    let isHere = true;
    void bridge.names(unread, (found) => { if (isHere) change({ do: "found", found }); })
      .then(() => undefined, () => { if (isHere) unread.forEach((path) => change({ do: "found", found: { path, proposal: null } })); });
    return () => {
      isHere = false;
      void bridge.leaveNames();
    };
  }, [bridge, isOpen, files.length, next === undefined]);

  const open = (ids?: number[]) => {
    change({ do: "open" });
    if (ids) desk.rows.filter(({ id }) => !ids.includes(id)).forEach(({ file }) => change({ do: "takeOff", path: file.path }));
    setOpen(true);
  };

  const rename = async () => {
    change({ do: "begin" });
    const wanted = renames(files, naming);
    const ends = await bridge.rename(wanted).catch((why: unknown) => wanted.map(({ path }) => ({ path, new: null, why: String(why) })));
    const done = ends.flatMap((end) => (end.new === null ? [] : [{ path: end.path, new: end.new }]));
    const infos = await bridge.files(done.map((end) => end.new));
    changeDesk({ do: "renamed", files: new Map(done.flatMap((end) => infos.filter(({ path }) => path === end.new).map((info) => [end.path, info] as const))) });
    const failed = Object.fromEntries(ends.flatMap(({ path, why }) => (why === null ? [] : [[path, why]])));
    change({ do: "over", failed });
    if (Object.keys(failed).length === 0) setOpen(false);
  };

  return { naming, change, rows, isOpen: isOpen && desk.rows.length > 0, unread: unread.length, open, close: () => setOpen(false), rename: () => void rename() };
}
