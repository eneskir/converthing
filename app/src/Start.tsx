import { Icon } from "./Icon.tsx";
import { size, words } from "./words.ts";

interface Props {
  choose: () => void;
  /** How many files were in the list that somebody emptied. */
  before: number;
  bringBack: () => void;
}

export function Start({ choose, before, bringBack }: Props) {
  return (
    <main className="start">
      <div className="drop" onClick={choose}>
        <Icon shape="drop" />
        <h1>{words.drop}</h1>
        <p className="soft">{words.andKept}</p>
        <button type="button" className="go">{words.choose}</button>
        {before > 0 && <button type="button" className="act" onClick={(event) => { event.stopPropagation(); bringBack(); }}>{words.bringBack(before)}</button>}
      </div>
      <dl className="try">
        <div><dt>photo.<span className="pair"><s>heic</s> <span className="mark">jpg</span></span></dt><dd>{words.tryEnding}</dd></div>
        <div><dt>boat-trip.mp4 <span className="pair"><s>{size(312e6)}</s> <span className="mark">{size(20e6)}</span></span></dt><dd>{words.tryLimit}</dd></div>
        <div><dt>face.jpg <span className="pair"><s>4032 × 3024</s> <span className="mark">600 × 600</span></span></dt><dd>{words.tryDots}</dd></div>
      </dl>
    </main>
  );
}
