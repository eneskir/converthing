import { useEffect, useRef } from "react";

import type { Bridge } from "./bridge.ts";
import type { Act, Desk, Row, Sight } from "./rows.ts";

/** Twice the size it is shown in, for sharp screens. */
const SMALL_PICTURE = 112;
/** The longest side of the picture of a file that is shown alone, in dots. */
export const LARGE_PICTURE = 1600;
const HANDS = 3;
/** What is seen within so many milliseconds comes into the list at once, as a long list takes a while to draw. */
const TOGETHER = 100;

/** Whether a file is looked at as soon as it is there. One in the cloud would be fetched for that, so somebody has to open it first. */
const isLookedAt = ({ file, id }: Row, open: number | null, isAlone: boolean) => file.what !== null && (!file.isAway || isAlone || id === open);

/** Whether its large picture comes with the first look at it. */
export const comesLarge = (row: Row, isAlone: boolean) => isAlone && row.file.what !== null && !row.measures && row.isLarge === undefined;

/** Asks for the measures and the small picture of each file in the list, a few at a time, or for the large one of a lone file.
 * What left the list is not asked for. */
export function useLooks(bridge: Bridge, { rows, before, open }: Desk, change: (action: Act) => void) {
  const work = useRef({ ids: new Set<number>(), asked: new Set<number>(), waiting: [] as Row[], hands: 0, looks: new Map<number, Sight>(), pictures: new Set<string>() }).current;

  useEffect(() => {
    work.ids = new Set(rows.map(({ id }) => id));
    work.asked.forEach((id) => { if (!work.ids.has(id)) work.asked.delete(id); });
    const fresh = rows.filter((row) => isLookedAt(row, open, rows.length === 1) && !row.measures && !work.asked.has(row.id));
    fresh.forEach(({ id }) => work.asked.add(id));
    work.waiting.push(...fresh);

    const tell = () => {
      const looks = work.looks;
      work.looks = new Map();
      change({ do: "looked", looks });
    };
    const hand = async () => {
      work.hands += 1;
      for (let row = work.waiting.shift(); row; row = work.waiting.shift()) {
        const { id, file } = row;
        if (!work.ids.has(id)) continue;
        // A damaged file has neither; converting it says why.
        const isLarge = work.ids.size === 1;
        const look = await bridge.look(file.path, isLarge ? LARGE_PICTURE : SMALL_PICTURE).catch(() => null);
        if (look?.picture) work.pictures.add(look.picture);
        if (!look && !isLarge || !work.ids.has(id)) continue;
        if (work.looks.size === 0) setTimeout(tell, isLarge ? 0 : TOGETHER);
        work.looks.set(id, { ...(look ?? { picture: null }), isLarge });
      }
      work.hands -= 1;
    };
    while (work.hands < Math.min(HANDS, work.hands + work.waiting.length)) void hand();
  }, [bridge, rows, open, change, work]);

  useEffect(() => {
    const isShown = new Set([...rows, ...(before?.rows ?? [])].map(({ picture }) => picture));
    work.pictures.forEach((picture) => {
      if (isShown.has(picture) || [...work.looks.values()].some((look) => look.picture === picture)) return;
      URL.revokeObjectURL(picture);
      work.pictures.delete(picture);
    });
  }, [rows, before, work]);
}
