import { useEffect, useReducer, useState } from "react";

import type { Bridge, News } from "./bridge.ts";
import { canBeShown, type Desk } from "./rows.ts";
import { actShow, EMPTY_SHOW } from "./slides.ts";

/** The one video of the pictures in the list. It is kept while its page is closed. */
export function useSlides(bridge: Bridge, { rows, folder }: Desk) {
  const [show, change] = useReducer(actShow, EMPTY_SHOW);
  const [isOpen, setOpen] = useState(false);
  /** Rows that stay out of it, because others were chosen for it. */
  const [aside, setAside] = useState<number[]>([]);
  const isBusy = show.state.is === "working";

  useEffect(() => {
    if (isOpen && !isBusy) change({ do: "come", files: rows.filter((row) => canBeShown(row) && !aside.includes(row.id)).map(({ id }) => ({ row: id, count: 1, why: null })) });
  }, [rows, aside, isOpen, isBusy]);

  const open = (ids?: number[]) => {
    const out = ids ? rows.map(({ id }) => id).filter((id) => !ids.includes(id)) : [];
    setAside(out);
    // Pictures that left the list go first. Somebody who took all of them out begins anew.
    change({ do: "keep", rows: show.leaves.length === 0 ? [] : rows.map(({ id }) => id).filter((id) => !out.includes(id)) });
    setOpen(true);
  };

  const make = async () => {
    change({ do: "begin" });
    const files = new Map(rows.map(({ id, file }) => [id, file]));
    const pictures = show.leaves.map(({ row, seconds }) => ({ file: files.get(row)!.path, seconds }));
    const name = show.name?.trim() || files.get(show.leaves[0]!.row)!.name;
    const asked = { pictures, each: show.each, sound: show.sound?.path ?? null, name, folder, under: show.under };
    const end = await bridge.show(asked, (news) => { if (news.is === "working") change({ do: "news", news }); })
      .catch((why: unknown): News => ({ is: "failed", place: pictures.length, why: { word: "disk", bytes: null, detail: String(why) } }));
    change({ do: "news", news: end });
  };

  return { show, change, isOpen, open, close: () => setOpen(false), make: () => void make() };
}

export type Slides = ReturnType<typeof useSlides>;
