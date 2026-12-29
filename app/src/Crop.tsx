import { useEffect, useRef, useState } from "react";

import { type Area, CORNERS, EDGES, type Grip, isWhole, move, pull, stretch, WHOLE } from "./crop.ts";
import { type Cut, type Dots, grown, reshaped } from "./cut.ts";
import { Icon } from "./Icon.tsx";
import { words } from "./words.ts";

interface Props {
  picture: string;
  size: Dots;
  cut: Cut | null;
  /** Without the buttons below it. */
  isSmall: boolean;
  isDisabled: boolean;
  change: (cut: Cut | null) => void;
}

const STEP = 0.01;
const percent = (share: number) => `${share * 100}%`;

/** The picture with the part that is kept. Its corners and edges are pulled freely, with Shift in the same shape, which locks on the corners tell; it is moved by hand or with the arrows, and grows with the wheel or + and -. */
export function Crop({ picture, size, cut, isSmall, isDisabled, change }: Props) {
  const photo = useRef<HTMLDivElement>(null);
  // The browser takes Shift during a pull for work with the keyboard, and would show an outline from then on.
  const [isByKeys, setIsByKeys] = useState(false);
  const [isLocked, setIsLocked] = useState(false);
  /** Goes on with what is being pulled when Shift comes or goes and the mouse rests. */
  const again = useRef<((keepsShape: boolean) => void) | null>(null);
  useEffect(() => {
    const lock = (is: boolean) => { setIsLocked(is); again.current?.(is); };
    const turn = (event: KeyboardEvent) => { if (event.key === "Shift" && !event.repeat) lock(event.type === "keydown"); };
    const leave = () => lock(false);
    addEventListener("keydown", turn);
    addEventListener("keyup", turn);
    addEventListener("blur", leave);
    return () => {
      removeEventListener("keydown", turn);
      removeEventListener("keyup", turn);
      removeEventListener("blur", leave);
    };
  }, []);
  const area = cut?.area ?? WHOLE;
  const [width, height] = size;
  const to = (next: Area) => change(reshaped(cut, size, next));
  const zoom = (times: number) => { if (!isDisabled) change(grown(cut, size, times)); };

  const hold = (grip: Grip | null) => (event: React.PointerEvent<HTMLElement>) => {
    if (isDisabled || event.button !== 0) return;
    event.stopPropagation();
    const { currentTarget: held, clientX, clientY, pointerId } = event;
    const { width: wide, height: tall } = photo.current!.getBoundingClientRect();
    held.setPointerCapture(pointerId);
    held.onpointermove = (moved) => {
      const [across, down] = [(moved.clientX - clientX) / wide, (moved.clientY - clientY) / tall];
      again.current = (keepsShape) => to(grip === null ? move(area, across, down) : (keepsShape ? stretch : pull)(area, grip, across, down));
      again.current(moved.shiftKey);
    };
    held.onlostpointercapture = () => { held.onpointermove = null; again.current = null; };
  };

  const place = (event: React.PointerEvent) => {
    if (isDisabled || event.button !== 0) return;
    const { left, top, width: wide, height: tall } = photo.current!.getBoundingClientRect();
    to(move(area, (event.clientX - left) / wide - area.left - area.width / 2, (event.clientY - top) / tall - area.top - area.height / 2));
  };

  // React listens to the wheel only passively, and then the page would scroll too.
  const wheel = useRef<(event: WheelEvent) => void>(undefined);
  wheel.current = (event) => { event.preventDefault(); zoom(1 + STEP * 5 * Math.sign(event.deltaY)); };
  useEffect(() => {
    const here = photo.current!;
    const turn = (event: WheelEvent) => wheel.current!(event);
    if (!isSmall) here.addEventListener("wheel", turn, { passive: false });
    return () => here.removeEventListener("wheel", turn);
  }, [isSmall]);

  const press = (event: React.KeyboardEvent) => {
    const step = event.shiftKey ? STEP * 5 : STEP;
    const next = {
      ArrowLeft: () => to(move(area, -step, 0)),
      ArrowRight: () => to(move(area, step, 0)),
      ArrowUp: () => to(move(area, 0, -step)),
      ArrowDown: () => to(move(area, 0, step)),
      "+": () => zoom(1 + STEP * 2),
      "-": () => zoom(1 - STEP * 2),
    }[event.key];
    if (!next || isDisabled) return;
    event.preventDefault();
    setIsByKeys(true);
    next();
  };

  const kept = { left: percent(area.left), top: percent(area.top), width: percent(area.width), height: percent(area.height) };
  const isAtMost = area.width > 0.9999 || area.height > 0.9999;
  return (
    <div className={isSmall ? "table small" : "table"}>
      <div className="frame">
        <div ref={photo} className="photo" data-locked={isLocked || undefined} style={{ aspectRatio: `${width} / ${height}`, width: `min(100cqw, ${(width / height) * 100}cqh)` }} onPointerDownCapture={() => setIsByKeys(false)} onPointerDown={place}>
          <img src={picture} alt="" draggable={false} />
          <div className="veil"><div style={kept} /></div>
          <div
            className="crop" data-whole={isWhole(area) || undefined} data-held={isDisabled || undefined} data-keys={isByKeys || undefined} role="group" tabIndex={0} aria-label={words.crop} onPointerDown={hold(null)} onKeyDown={press}
            onKeyUp={({ key }) => { if (key === "Tab") setIsByKeys(true); }} onBlur={() => setIsByKeys(false)}
            style={kept}
          >
            {[...EDGES, ...CORNERS].map((grip) => (
              <i key={grip.join("-")} data-grip={grip.map((edge) => edge ?? "x").join("")} onPointerDown={hold(grip)}>
                {!grip.includes(null) && <span className="full"><Icon shape="lock" /></span>}
              </i>
            ))}
          </div>
        </div>
      </div>
      {!isSmall && (
        <div className="tools">
          <button type="button" disabled={isDisabled} aria-label={words.cropSmaller} title={words.cropSmaller} onClick={() => zoom(1 - STEP * 5)}><svg viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5h10" /></svg></button>
          <button type="button" disabled={isDisabled || isAtMost} aria-label={words.cropLarger} title={words.cropLarger} onClick={() => zoom(1 + STEP * 5)}><svg viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5h10M5 0v10" /></svg></button>
        </div>
      )}
      <output className="unseen">{cut && words.cropAt(...([area.left, area.top, area.width].map((share) => Math.round(share * 100)) as [number, number, number]))}</output>
    </div>
  );
}
