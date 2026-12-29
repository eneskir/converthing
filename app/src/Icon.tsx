import { useId } from "react";

import { LARGE, type Shape, type Sign, SIGNS } from "./signs.ts";

/** Stands beside a word, never for one. */
export function Icon({ shape, look = "icon", large }: { shape: Shape; look?: string; large?: boolean }) {
  const cut = useId();
  const drawn = large ? LARGE[shape] : undefined;
  const { body, lines, spots, under, cut: gap, beside }: Sign = drawn ?? SIGNS[shape];
  const side = drawn ? 24 : 16;
  return (
    <svg className={look} data-shape={shape} viewBox={`0 0 ${side} ${side}`} aria-hidden="true">
      {beside && <path className="lines" d={beside} />}
      {body && (
        <>
          <mask id={cut} maskUnits="userSpaceOnUse" x="0" y="0" width={side} height={side}><path className="all" d={`M0 0h${side}v${side}H0z`} />{lines && <path className="lines" d={lines} />}{spots && <path className="spots" d={spots} />}{gap && <path className="lines" d={gap} />}</mask>
          <path className="body" d={body} mask={`url(#${cut})`} />
        </>
      )}
      {lines && <path className="lines on" d={lines} />}
      {spots && <path className="spots on" d={spots} />}
      {under && <path className="spots on" d={under} />}
    </svg>
  );
}
