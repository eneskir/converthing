import { useEffect, useState } from "react";

import type { Bridge } from "./bridge.ts";
import type { Row } from "./rows.ts";
import "./apart.css";
import { words } from "./words.ts";

interface Props {
  bridge: Bridge;
  row: Row;
  /** In the panel of one file among others. */
  isSmall: boolean;
  /** Shows this picture, or the original without one. */
  children: (picture?: string) => React.ReactNode;
}

const SIDES = ["original", "result"] as const;
const LARGE = 1600;

/** A picture that loses its background, before it is converted: what will be left of it, or the original. */
export function Cleared({ bridge, row: { file: { path } }, isSmall, children }: Props) {
  const [side, setSide] = useState<(typeof SIDES)[number]>("result");
  const [picture, setPicture] = useState<string | null>();
  useEffect(() => {
    setPicture(undefined);
    let isHere = true;
    const asked = bridge.cleared(path, LARGE).catch(() => null);
    void asked.then((address) => { if (isHere) setPicture(address); });
    return () => {
      isHere = false;
      void asked.then((address) => { if (address) URL.revokeObjectURL(address); });
    };
  }, [bridge, path]);
  const isCleared = side === "result" && Boolean(picture);
  return (
    <div className={isSmall ? "apart small" : "apart"}>
      <div className="seen" data-clear={isCleared || undefined}>{children(isCleared ? picture! : undefined)}</div>
      <div className="sides two kinds">
        <div className="joined">
          {SIDES.map((one) => <button key={one} type="button" aria-pressed={one === side} onClick={() => setSide(one)}>{words.apart[one]}</button>)}
        </div>
        <small role="status">{side === "result" && (picture === undefined ? words.touch.waits : picture === null ? words.noPicture : "")}</small>
      </div>
    </div>
  );
}
