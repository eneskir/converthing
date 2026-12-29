import type { Bridge } from "./bridge.ts";
import { Icon } from "./Icon.tsx";
import { lastPart } from "./path.ts";
import type { act, Desk } from "./rows.ts";
import { words } from "./words.ts";

interface Props {
  bridge: Bridge;
  desk: Desk;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

/** Where the results go, and another place for them. */
export function SaveIn({ bridge, desk: { folder }, change }: Props) {
  const choose = async () => {
    const chosen = await bridge.chooseFolder();
    if (chosen) change({ do: "saveIn", folder: chosen });
  };
  return (
    <div className="where">
      <Icon shape="folder" />
      <span title={folder ?? undefined}><span className="unseen">{words.usualPlace}{words.marks.colon}</span>{folder === null ? words.besideLong : lastPart(folder)}</span>
      <button type="button" className="act" onClick={() => void choose()}>{words.otherPlace}</button>
      {folder !== null && <button type="button" className="act back" onClick={() => change({ do: "saveIn", folder: null })}>{words.besideLong}</button>}
    </div>
  );
}
