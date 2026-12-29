import { useEffect, useLayoutEffect, useRef } from "react";

/** The shortest the line gets, so that a hand can still take it. */
const LEAST = 32;
/** So long the line stays plain after the last move, in milliseconds. */
const AFTER = 700;

/** Where in a long list one is: a line in the tone of the sheet, outside of it. The list has no scrollbar of its own. */
export function Slide({ of }: { of: React.RefObject<HTMLElement | null> }) {
  const line = useRef<HTMLElement>(null);

  const place = () => {
    const [bar, view] = [line.current!, of.current!];
    const { room, length, way } = measure(bar, view);
    bar.hidden = way < 1;
    bar.style.height = `${length}px`;
    bar.style.translate = `0 ${way < 1 ? 0 : ((room - length) * view.scrollTop) / way}px`;
  };
  // The list has another length after every change.
  useLayoutEffect(place);

  useEffect(() => {
    const [bar, view] = [line.current!, of.current!];
    let rest: number | undefined;
    const move = () => {
      place();
      bar.dataset.moving = "";
      clearTimeout(rest);
      rest = window.setTimeout(() => delete bar.dataset.moving, AFTER);
    };
    const watcher = new ResizeObserver(place);
    watcher.observe(view);
    view.addEventListener("scroll", move, { passive: true });
    return () => {
      clearTimeout(rest);
      watcher.disconnect();
      view.removeEventListener("scroll", move);
    };
  }, [of]);

  const hold = (event: React.PointerEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    const [bar, view] = [line.current!, of.current!];
    const { room, length, way } = measure(bar, view);
    const box = bar.getBoundingClientRect();
    // Beside the line, its middle comes to the pointer first.
    if (event.clientY < box.top || event.clientY > box.bottom) view.scrollTop += ((event.clientY - (box.top + box.bottom) / 2) * way) / (room - length);
    const [from, begun] = [event.clientY, view.scrollTop];
    const track = event.currentTarget;
    track.setPointerCapture(event.pointerId);
    track.onpointermove = (moved) => { view.scrollTop = begun + ((moved.clientY - from) * way) / (room - length); };
    track.onlostpointercapture = () => { track.onpointermove = null; };
  };

  return <div className="slide" aria-hidden="true" onPointerDown={hold}><i ref={line} /></div>;
}

/** The room for the line, how long it is, and how far the list can go. */
function measure(bar: HTMLElement, { clientHeight, scrollHeight }: HTMLElement) {
  const room = bar.parentElement!.clientHeight;
  return { room, length: Math.min(room, Math.max(LEAST, (room * clientHeight) / scrollHeight)), way: scrollHeight - clientHeight };
}
