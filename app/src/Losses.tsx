import { useEffect, useRef, useState } from "react";

import type { Loss } from "./bridge.ts";
import { LEFT_OUT } from "./losses.ts";
import { said, words } from "./words.ts";

interface Props {
  losses: Loss[];
  /** How many layers the original has. */
  layers?: number;
  /** The layers this result goes without. */
  without?: string[];
  isDisabled?: boolean;
  leaveOut?: (layers: string[]) => void;
}

const NONE: string[] = [];

const byLayer = (losses: Loss[]) => Map.groupBy(losses.filter(({ layer }) => layer !== ""), ({ layer }) => layer);

/** All of it in one line, and how many layers may look different. */
export function summary(losses: Loss[]): { changed: number; told: string } {
  const layers = byLayer(losses);
  const gone = [...layers.values()].filter((whats) => whats.some(({ what }) => what.startsWith(LEFT_OUT))).length;
  const changed = layers.size - gone;
  const alone = losses.length === 1 && layers.size === 0 ? said(losses[0]!.what) : words.losses(losses.length);
  return { changed, told: [changed > 0 && words.layers(changed), gone > 0 && words.layersOut(gone)].filter(Boolean).join(words.marks.comma) || alone };
}

export function Losses({ losses, layers = 0, without = NONE, isDisabled = false, leaveOut }: Props) {
  const [isOpen, setOpen] = useState(false);
  const [out, setOut] = useState(without);
  const whole = useRef<HTMLDivElement>(null);
  useEffect(() => { if (isOpen) whole.current?.scrollIntoView({ block: "nearest" }); }, [isOpen]);
  if (losses.length === 0) return null;
  if (losses.length === 1 && losses[0]!.layer === "") return <p className="losses">{said(losses[0]!.what)}</p>;
  const ofLayers = byLayer(losses);
  const others = losses.filter(({ layer }) => layer === "");
  const { changed, told } = summary(losses);
  const isOther = out.length !== without.length || out.some((layer) => !without.includes(layer));
  const mark = (layer: string, isOut: boolean) => setOut(isOut ? [...out, layer] : out.filter((one) => one !== layer));
  return (
    <div ref={whole} className="losses">
      <button type="button" className={changed > 0 ? "link changed" : "link"} aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>{told}</button>
      {isOpen && others.length > 0 && <ul>{others.map(({ what }) => <li key={what}>{said(what)}</li>)}</ul>}
      {isOpen && ofLayers.size > 0 && (
        <fieldset disabled={isDisabled}>
          {layers > 1 && <legend>{words.layersSay}</legend>}
          {[...ofLayers].map(([layer, whats]) => (
            <label key={layer}>
              {layers > 1 ? <input type="checkbox" checked={!out.includes(layer)} onChange={(event) => mark(layer, !event.target.checked)} /> : <span />}
              <span><b>{layer}</b><br />{whats.map(({ what }) => said(what)).join(words.marks.semicolon)}</span>
            </label>
          ))}
          {isOther && out.length < layers && <button type="button" className="again" onClick={() => leaveOut?.(out)}>{words.layersAgain(out)}</button>}
          {out.length >= layers && layers > 1 && <p role="status">{words.layersKeepOne}</p>}
        </fieldset>
      )}
    </div>
  );
}
