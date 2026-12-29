import { useEffect, useState } from "react";

import type { About as Told, Bridge } from "./bridge.ts";
import { Icon } from "./Icon.tsx";
import { words } from "./words.ts";

/** What the program is, and the licences of all that is in it. */
export function About({ bridge }: { bridge: Bridge }) {
  const [about, setAbout] = useState<Told>();
  const [isOpen, setOpen] = useState(false);
  useEffect(() => {
    let isHere = true;
    void bridge.about().then((told) => { if (isHere) setAbout(told); }, () => {});
    return () => { isHere = false; };
  }, [bridge]);
  if (!about) return null;
  return (
    <section>
      <h2>{words.about.title}</h2>
      <div className="about">
        <p>Converthing {about.version}</p>
        <small>{words.about.says}</small>
        {about.notices && <button type="button" className="act" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}><Icon shape="down" />{words.about.licences}</button>}
        {isOpen && <pre tabIndex={0} aria-label={words.about.licences}>{about.notices}</pre>}
      </div>
    </section>
  );
}
