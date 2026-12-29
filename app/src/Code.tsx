import { useEffect, useState } from "react";

import type { Bridge, Code, CodeSort } from "./bridge.ts";
import "./titles.css";

/** Undefined until the converter has drawn it, and when the file holds nothing for it. */
function useCode(bridge: Bridge, path: string, sort: CodeSort): Code | undefined {
  const [code, setCode] = useState<Code & { path: string; sort: CodeSort }>();
  useEffect(() => {
    let isHere = true;
    const asked = bridge.code(path, sort).catch(() => null);
    void asked.then((made) => { if (made && isHere) setCode({ ...made, path, sort }); });
    return () => {
      isHere = false;
      void asked.then((made) => { if (made) URL.revokeObjectURL(made.picture); });
    };
  }, [bridge, path, sort]);
  return code?.path === path && code.sort === sort ? code : undefined;
}

/** The code that the file becomes. */
export function CodeSheet({ bridge, path, sort, isSmall }: { bridge: Bridge; path: string; sort: CodeSort; isSmall?: boolean }) {
  const code = useCode(bridge, path, sort);
  const picture = code && <img className={isSmall ? "preview" : "code"} src={code.picture} alt="" />;
  return isSmall ? picture ?? null : <div className="look">{picture}</div>;
}

/** The link, without what every link begins with. */
export function CodeLink({ bridge, path }: { bridge: Bridge; path: string }) {
  const link = useCode(bridge, path, "qr")?.link;
  return <p className="soft address" title={link}>{link?.replace(/^https?:[/][/]/i, "").replace(/[/]$/, "")}</p>;
}
