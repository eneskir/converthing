import { useEffect, useState } from "react";

import { type Bridge, type Look, LOOKS } from "./bridge.ts";
import type { act, Row } from "./rows.ts";
import { askedPart, isAll, type Stretch } from "./stretch.ts";
import { words } from "./words.ts";

interface Props {
  bridge: Bridge;
  row: Row;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

/** The longest side of each picture in dots. */
const LARGE = 1280;

/** The ways a sound can be drawn. Those with a tick are saved. */
export function Looks({ bridge, row, isDisabled, change }: Props) {
  const mark = (look: Look, is: boolean) => change({ do: "looks", id: row.id, looks: LOOKS.filter((one) => (one === look ? is : row.looks.includes(one))) });
  return (
    <div className="looks">
      {LOOKS.map((look) => (
        <label key={look}>
          <span className="called">
            <input type="checkbox" disabled={isDisabled} checked={row.looks.includes(look)} onChange={(event) => mark(look, event.target.checked)} />
            <b>{words.looks[look]}</b><small>{words.lookSays[look]}</small>
          </span>
          <Drawing bridge={bridge} path={row.file.path} look={look} stretch={row.stretch} />
        </label>
      ))}
    </div>
  );
}

function Drawing({ bridge, path, look, stretch }: { bridge: Bridge; path: string; look: Look; stretch: Stretch }) {
  const [picture, setPicture] = useState<string | null>();
  useEffect(() => {
    setPicture(undefined);
    let isHere = true;
    const asked = bridge.drawn(path, look, LARGE, isAll(stretch) ? null : askedPart(stretch)).catch(() => null);
    void asked.then((address) => { if (isHere) setPicture(address); });
    return () => {
      isHere = false;
      void asked.then((address) => { if (address) URL.revokeObjectURL(address); });
    };
  }, [bridge, path, look, stretch]);
  return <span className="paper" data-empty={!picture || undefined}>{picture ? <img src={picture} alt="" /> : picture === null && words.noPicture}</span>;
}
