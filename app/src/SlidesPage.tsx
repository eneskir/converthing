import { useRef } from "react";

import { Beside } from "./Beside.tsx";
import type { Bridge, FileInfo } from "./bridge.ts";
import { Leaves } from "./Leaves.tsx";
import { LimitField } from "./LimitField.tsx";
import { nameOf } from "./many.ts";
import { OneFile } from "./OneFile.tsx";
import type { act, Desk } from "./rows.ts";
import { lasts, SecondsField } from "./SecondsField.tsx";
import { ofChosen, times, usual, whole } from "./slides.ts";
import { usePictures } from "./usePictures.ts";
import type { Slides } from "./useSlides.ts";
import { duration, words } from "./words.ts";
import "./slides.css";

interface Props {
  bridge: Bridge;
  desk: Desk;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  slides: Slides;
  choose: () => void;
}

/** As a camera takes them, until the measures are known. */
const USUAL_RATIO = 3 / 2;
const MINUTE = 60;
/** A time that came of a division is not told to the hundredth, unless nothing would be left of it. */
const rounded = (seconds: number) => lasts(seconds, seconds < 1 ? 2 : 1);

/** The pictures of the list, each with its time, and the one video of them. */
export function SlidesPage({ bridge, desk, change, slides: { show, change: changeShow, make, close }, choose }: Props) {
  const { rows } = desk;
  const isBusy = show.state.is === "working";
  const list = useRef<HTMLUListElement>(null);
  const seen = usePictures(bridge, rows, list);
  const shown = times(show);
  const all = whole(show);
  const own = ofChosen(show);
  const takeSound = async (file: FileInfo | null) => {
    const seconds = file && (await bridge.measures(file.path).catch(() => null))?.seconds;
    changeShow({ do: "sound", sound: file && { path: file.path, seconds: seconds ?? null } });
  };
  return (
    <OneFile
      bridge={bridge} desk={desk} change={change} many={show} changeMany={changeShow} choose={choose} make={make} back={close} list={list}
      title={words.slides.title} facts={`${words.kinds.picture(show.leaves.length)}${words.marks.comma}${all < MINUTE ? rounded(all) : duration(all)}`} ending="mp4" makes={words.slides.make}
      chosen={words.chosen(show.chosen.length, "pictures")}
      grid={(
        <Leaves
          list={list} label={words.slides.pictures} look="leaves shown" rows={rows} many={show} change={changeShow}
          tell={({ row: id, seconds }, at, row) => {
            const below = seconds === null ? rounded(shown[at]!) : lasts(shown[at]!);
            const [width, height] = row.measures?.size ?? [USUAL_RATIO, 1];
            const picture = `${id} 0`;
            return { wanted: picture, picture: seen.get(picture), ratio: width / height, turns: 0, label: words.slides.says(at + 1, nameOf(row), below), below, isChanged: seconds !== null };
          }}
        />
      )}
      forChosen={(
        <label>
          {words.slides.lasts}
          <SecondsField label={words.slides.lasts} seconds={own ?? null} rest={own === undefined ? words.mixed : rounded(usual(show))} isDisabled={false} change={(seconds) => changeShow({ do: "last", seconds })} />
        </label>
      )}
    >
      <div className="line">
        <span>{words.slides.each}</span>
        <SecondsField label={words.slides.each} seconds={show.each} rest={rounded(usual(show))} isDisabled={isBusy} change={(seconds) => changeShow({ do: "each", seconds })} />
      </div>
      <Beside bridge={bridge} name={words.slides.sound} is={({ what }) => what?.family === "sound"} wrong={words.beside.noSound} path={show.sound?.path ?? null} isDisabled={isBusy} take={(file) => void takeSound(file)} />
      <div className="line">
        <span>{words.howBig}</span>
        <LimitField label={words.howBig} under={show.under} isDisabled={isBusy} change={(under) => changeShow({ do: "limit", under })} />
      </div>
    </OneFile>
  );
}
