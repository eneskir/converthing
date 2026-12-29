import { useEffect, useRef, useState } from "react";

import type { Book, Leaf } from "./book.ts";
import type { Bridge } from "./bridge.ts";
import type { Row } from "./rows.ts";

/** Twice the size it is shown in, for sharp screens. */
const LONGEST = 300;
const STRAIGHT = " straight";

export interface Seen {
  address: string;
  ratio: number;
}

/** Null where there is none. */
export type Pictures = Map<string, Seen | null>;

const plainOf = ({ row, number }: Leaf) => `${row} ${number}`;

const isToBeStraight = (leaf: Leaf, { straightens }: Book) => straightens && !leaf.asItIs;

/** Of the sheet of paper that was found in a photo. */
const straightOf = (leaf: Leaf, seen: Pictures) => seen.get(plainOf(leaf) + STRAIGHT) ?? null;

/** The name of the picture that a page is to be shown with. */
export const wantedOf = (leaf: Leaf, { file: { what } }: Row, book: Book) => plainOf(leaf) + (isToBeStraight(leaf, book) && what?.canBeStraightened ? STRAIGHT : "");

/** As it lies in its file until it is known better. */
export const shownOf = (leaf: Leaf, book: Book, seen: Pictures) => (isToBeStraight(leaf, book) ? straightOf(leaf, seen) : null) ?? seen.get(plainOf(leaf));

/** What can be done about the paper in the chosen pages: leaving a straightened one as it was comes first. */
export function paperIn(book: Book, seen: Pictures): "straight" | "asItIs" | null {
  const found = book.leaves.filter((leaf) => book.straightens && book.chosen.includes(leaf.id) && straightOf(leaf, seen));
  if (found.length === 0) return null;
  return found.every(({ asItIs }) => asItIs) ? "asItIs" : "straight";
}

/** Asks for the pictures of the pages in sight, a few at a time. */
export function usePictures(bridge: Bridge, rows: Row[], list: React.RefObject<HTMLUListElement | null>): Pictures {
  const [seen, setSeen] = useState<Pictures>(new Map());
  const paths = useRef(new Map<number, string>());
  paths.current = new Map(rows.map((row) => [row.id, row.file.path]));

  useEffect(() => {
    let [isHere, free, wanted] = [true, 3, [] as string[]];
    const asked = new Set<string>();
    const addresses: string[] = [];
    const take = async (page: string): Promise<Seen | null> => {
      const [row, number] = page.split(" ").map(Number) as [number, number];
      const address = await (page.endsWith(STRAIGHT) ? bridge.straightLeaf : bridge.leaf)(paths.current.get(row)!, number, LONGEST);
      if (address === null) return null;
      addresses.push(address);
      const image = new Image();
      image.src = address;
      await image.decode();
      return { address, ratio: image.naturalWidth / image.naturalHeight };
    };
    const go = () => {
      for (; isHere && free > 0 && wanted.length > 0; free -= 1) {
        const page = wanted.shift()!;
        void take(page).catch(() => null).then((picture) => {
          free += 1;
          if (isHere) setSeen((others) => new Map(others).set(page, picture));
          else addresses.forEach((address) => URL.revokeObjectURL(address));
          go();
        });
      }
    };
    const watcher = new IntersectionObserver((entries) => {
      const pages = entries.filter((entry) => entry.isIntersecting).map(({ target }) => (target as HTMLElement).dataset.page!);
      // Straightening takes long; until then the photo is seen as it lies.
      const both = [...pages.map((page) => page.replace(STRAIGHT, "")), ...pages.filter((page) => page.endsWith(STRAIGHT))];
      const fresh = both.filter((page) => !asked.has(page) && asked.add(page));
      // What came into sight last is what somebody looks at.
      wanted = [...fresh, ...wanted];
      go();
    }, { root: list.current, rootMargin: "300px 0px" });
    const watch = () => list.current?.querySelectorAll(".leaf").forEach((leaf) => watcher.observe(leaf));
    watch();
    const changes = new MutationObserver((records) => {
      // Asked anew, the watcher tells once more of a page that wants another picture and did not move.
      for (const { type, target } of records) if (type === "attributes") watcher.unobserve(target as Element);
      watch();
    });
    changes.observe(list.current!, { childList: true, subtree: true, attributeFilter: ["data-page"] });
    return () => {
      isHere = false;
      watcher.disconnect();
      changes.disconnect();
      addresses.forEach((address) => URL.revokeObjectURL(address));
    };
  }, [bridge, list]);
  return seen;
}
