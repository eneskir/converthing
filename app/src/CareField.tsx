import { useEffect, useState } from "react";

import type { Bridge, Care } from "./bridge.ts";
import { Picker } from "./Picker.tsx";
import type { act, Row } from "./rows.ts";
import { words } from "./words.ts";

/** How carefully what is said in a sound or a video is written down. */
export function CareField({ bridge, row, isDisabled, change }: { bridge: Bridge; row: Row; isDisabled: boolean; change: React.Dispatch<Parameters<typeof act>[1]> }) {
  const [cares, setCares] = useState<Care[]>([]);
  useEffect(() => {
    let isHere = true;
    void bridge.cares().catch(() => []).then((found) => { if (isHere) setCares(found); });
    return () => { isHere = false; };
  }, [bridge]);
  const { speech } = words;
  // A video that has subtitles gives those.
  const own: Care | null = row.measures?.hasSubtitles ? null : "accurate";
  const care = row.care ?? own;
  const shown = care ? speech[care] : speech.kept;
  return (
    <div className="line">
      <span>{speech.title}</span>
      <Picker
        label={`${speech.title}${words.marks.colon}${shown}`} shown={shown} look={care === own ? "pick more" : "pick more chosen"} current={care} isChanged={false} isDisabled={isDisabled}
        choices={[...(own ? [] : [{ ending: null, told: speech.kept, note: speech.says.kept }]), ...cares.map((one) => ({ ending: one, told: speech[one], note: speech.says[one] }))]}
        choose={(one) => change({ do: "care", id: row.id, care: one === own ? null : (one as Care | null) })}
      />
    </div>
  );
}
