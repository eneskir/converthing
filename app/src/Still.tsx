import { useEffect, useState } from "react";

import type { Bridge } from "./bridge.ts";
import type { Row } from "./rows.ts";
import { words } from "./words.ts";

/** The longest side in dots. */
const LARGE = 1600;

/** What is seen while a sound plays that becomes a video: the picture somebody chose, or what the converter shows without one. */
export function Still({ bridge, row: { file: { path }, still }, look }: { bridge: Bridge; row: Row; look: string }) {
  const [picture, setPicture] = useState<string | null>();
  useEffect(() => {
    setPicture(undefined);
    let isHere = true;
    const asked = (still === null ? bridge.standing(path, LARGE) : bridge.preview(still, LARGE)).catch(() => null);
    void asked.then((address) => { if (isHere) setPicture(address); });
    return () => {
      isHere = false;
      void asked.then((address) => { if (address) URL.revokeObjectURL(address); });
    };
  }, [bridge, path, still]);
  if (picture) return <img className={look} src={picture} alt="" />;
  return picture === null && <p className="soft">{words.noPicture}</p>;
}
