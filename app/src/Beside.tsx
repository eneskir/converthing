import { useEffect, useRef, useState } from "react";

import type { Bridge, FileInfo } from "./bridge.ts";
import { lastPart } from "./path.ts";
import { Picker } from "./Picker.tsx";
import { words } from "./words.ts";

interface Props {
  bridge: Bridge;
  name: string;
  /** What it has to be. */
  is: (file: FileInfo) => boolean;
  /** What is said of a file that is something else. */
  wrong: string;
  path: string | null;
  isDisabled: boolean;
  /** Null takes it off again. */
  take: (file: FileInfo | null) => void;
}

const OTHER = "other";

/** Another file that goes into the result: a sound for pictures, a picture for a sound. */
export function Beside({ bridge, name, is, wrong, path, isDisabled, take }: Props) {
  const [isWrong, setWrong] = useState(false);
  const line = useRef<HTMLDivElement>(null);
  const hasChosen = useRef(false);

  // One button takes the place of the other, and the keyboard stays there.
  useEffect(() => {
    if (hasChosen.current) line.current!.querySelector("button")!.focus();
    hasChosen.current = false;
  }, [path]);

  const give = (file: FileInfo | null) => {
    hasChosen.current = true;
    setWrong(false);
    take(file);
  };
  const choose = async () => {
    const files = await bridge.files(await bridge.chooseFiles());
    const found = files.find(is);
    if (found) give(found);
    else setWrong(files.length > 0);
  };
  const label = `${name}${words.marks.colon}${path === null ? words.pickOne : lastPart(path)}`;
  return (
    <div className="line" ref={line}>
      <span>{name}</span>
      {path === null
        ? <button type="button" className="box" disabled={isDisabled} aria-label={label} onClick={() => void choose()}>{words.pickOne}</button>
        : (
          <Picker
            label={label} shown={lastPart(path)} look="pick mark named" current={undefined} isChanged isDisabled={isDisabled}
            choices={[{ ending: OTHER, told: words.beside.change }, { ending: null, told: words.takeOff }]} choose={(wanted) => (wanted === OTHER ? void choose() : give(null))}
          />
        )}
      {isWrong && <small className="failed" role="alert">{wrong}</small>}
    </div>
  );
}
