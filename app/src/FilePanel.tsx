import { Apart } from "./Apart.tsx";
import { Beside } from "./Beside.tsx";
import type { Bridge, CodeSort } from "./bridge.ts";
import { CodeLink, CodeSheet } from "./Code.tsx";
import { Crop } from "./Crop.tsx";
import { Cleared } from "./Cleared.tsx";
import { isEnlarged, sizeOf, times, told } from "./cut.ts";
import { kept, purpose } from "./Endings.tsx";
import { Icon } from "./Icon.tsx";
import { LimitField } from "./LimitField.tsx";
import { Looks } from "./Looks.tsx";
import { Losses } from "./Losses.tsx";
import { lastFurther, noteFurther } from "./further.ts";
import { PasswordField } from "./PasswordField.tsx";
import { type Choice, Picker } from "./Picker.tsx";
import { ScanFields } from "./Scan.tsx";
import { SizeField } from "./SizeField.tsx";
import { Still } from "./Still.tsx";
import { isRefused } from "./locked.ts";
import { Said, SubtitleField } from "./Subtitles.tsx";
import { lastPart } from "./path.ts";
import { type act, codeOf, canBeBound, canBeCleaned, canBecome, canBeCut, canBeFitted, canBeHeard, canBeShortened, canBeShown, canBeTouched, canComeBack, canMove, canPickSound, canTell, type Desk, endings, isDrawn, isDrawnOver, isLimited, isOfFrames, isRepaired, isSound, isSpoken, isStanding, isStill, result, results, type Row, willChange, wrongEnding } from "./rows.ts";
import { Stills, StillsFields } from "./Stills.tsx";
import { BEST_ONE, type Way } from "./stills.ts";
import { SoundField } from "./SoundField.tsx";
import { CareField } from "./CareField.tsx";
import { StretchFields, StretchStrip } from "./Stretch.tsx";
import { TouchFields } from "./TouchFields.tsx";
import { toldBy, unexpected } from "./traces.ts";
import { Traces } from "./Traces.tsx";
import type { Scan } from "./useScan.ts";
import { VoiceField } from "./VoiceField.tsx";
import { duration, ending, plain, size, words } from "./words.ts";

type Change = React.Dispatch<Parameters<typeof act>[1]>;

interface Props {
  bridge: Bridge;
  row: Row;
  desk: Desk;
  /** What was read on its pages, when they are pictures and it is seen large. */
  scan: Scan | null;
  /** Undefined when it is seen large already. */
  picture: string | null | undefined;
  change: Change;
  leaveOut: (row: Row, layers: string[]) => void;
  toPages: (isReadable?: boolean) => void;
  toHiding: () => void;
  toNames: () => void;
}

/** One file, and what becomes of it. */
export function FilePanel({ bridge, row, desk, scan, picture, change, leaveOut, toPages, toHiding, toNames }: Props) {
  const { id, file, measures, cut, state } = row;
  const isBusy = desk.underWay !== null;
  const isAlone = desk.rows.length === 1;
  const whole = file.ending ? `${file.name}.${file.ending}` : file.name;
  const wrong = wrongEnding(row);
  const odd = unexpected(toldBy(row));
  const isCompared = state.is === "done" && state.canCompare && !isStill(row, desk);
  const shown = (picture: string) => (canBeCut(row, desk) && measures?.size
    ? <Crop picture={picture} size={measures.size} cut={cut} isSmall isDisabled={isBusy} change={(next) => change({ do: "cut", id, cut: next })} />
    : <div className="titled"><img className="preview" src={picture} alt="" /><Said bridge={bridge} row={row} desk={desk} /></div>);
  const isTouchable = canBeTouched(row, desk);
  const seen = picture && (row.touch.noGround && isTouchable && !isCompared ? <Cleared bridge={bridge} row={row} isSmall>{(cleared) => shown(cleared ?? picture)}</Cleared> : shown(picture));
  const many = isTouchable ? row.touch.times : 1;
  const isGrowing = measures?.size && many > 1 && state.is !== "done";
  const facts = isGrowing ? [words.touch.grows(told(measures.size!), told(cut ? sizeOf(cut, many) : times(measures.size!, many)))] : [scan?.seen && words.scan.pages(scan.seen.pages.length), measures?.size?.join(" × "), measures?.seconds ? duration(measures.seconds) : undefined, size(file.bytes), row.password !== null && words.isLocked, odd && words.traces.has[odd]];
  return (
    <div className="says">
      {!isAlone && <button type="button" className="act" onClick={() => change({ do: "open", id: null })}><Icon shape="back" />{words.toList}</button>}
      <h1 title={whole}>{wrong === null ? whole : <><span className="stem">{file.name}</span>.<span className="wrong">{wrong}</span></>}</h1>
      {file.what?.ending === "url" ? <CodeLink bridge={bridge} path={file.path} /> : <p className="soft">{facts.filter(Boolean).join(words.marks.comma)}</p>}
      {!file.what && <p>{words.unknown}</p>}
      {file.what && !file.what.isNamedRight && <p>{words.really(ending(file.what.ending))}</p>}
      {state.is === "failed" && !isRefused(state) && (
        <p className="made failed" role="status" title={state.why.detail}>
          {words.why[state.why.word]}{state.why.bytes !== null && `${words.marks.stop}${words.needs(size(state.why.bytes))}`}
        </p>
      )}
      {state.is === "done" && (
        <div className="made">
          <p role="status"><Icon shape="ok" /><b>{lastPart(state.output)}</b><span className="weight">{size(state.bytes - (state.also?.bytes ?? 0))}</span></p>
          {state.also && <p><span /><b>{lastPart(state.also.output)}</b><span className="weight">{size(state.also.bytes)}</span></p>}
          {state.recovery && <p><span /><b>{lastPart(state.recovery.output)}</b><span className="weight">{size(state.recovery.bytes)}</span></p>}
          <Losses key={state.output} losses={state.losses} layers={state.layers} without={row.without} isDisabled={isBusy} leaveOut={(layers) => leaveOut(row, layers)} />
        </div>
      )}
      {!isAlone && isStill(row, desk) && <Stills bridge={bridge} row={row} desk={desk} picture={picture} isSmall isDisabled={isBusy} change={change} />}
      {!isAlone && isStanding(row, desk) && <Still bridge={bridge} row={row} look="preview" />}
      {seen && !isStill(row, desk) && !isStanding(row, desk) && (isCompared ? <Apart key={state.output} bridge={bridge} row={row} isSmall>{seen}</Apart> : seen)}
      {!isAlone && canBeShortened(row, desk) && !isStill(row, desk) && !isDrawn(row, desk) && <StretchStrip bridge={bridge} row={row} isDisabled={isBusy} isSmall change={change} />}
      <PasswordField row={row} isDisabled={isBusy} change={change} />
      {codeOf(row) && !isAlone && <CodeSheet bridge={bridge} path={file.path} sort={codeOf(row)!} isSmall />}
      <Choices bridge={bridge} row={row} desk={desk} scan={scan} isBusy={isBusy} change={change} toPages={toPages} toHiding={toHiding} toNames={toNames} />
      {!isAlone && isDrawn(row, desk) && <Looks bridge={bridge} row={row} isDisabled={isBusy} change={change} />}
    </div>
  );
}

/** So many stand in one row; the further ones share one button. */
const AT_HAND = 4;
/** Of how many colours a drawing can be made. */
const COLOURS = [2, 4, 8, 16, 32];

/** The ending of a file that gives an original back. */
const WAY_BACK = "recovery";

function Choices({ bridge, row, desk, scan, isBusy, change, toPages, toHiding, toNames }: { bridge: Bridge; row: Row; desk: Desk; isBusy: boolean; change: Change } & Pick<Props, "scan" | "toPages" | "toHiding" | "toNames">) {
  const { id, file: { what, name }, measures, cut } = row;
  if (!what) return null;
  const isWayBack = what.ending === WAY_BACK;
  // As it is, a locked file needs no password. The small file that gives an original back is good for nothing else.
  const kinds = endings(row, desk).filter((kind) => kind !== what.ending || !isWayBack && (row.password === null || isLimited(row, desk)));
  const wanted = result(row, desk);
  const current = wanted ?? what.ending;
  const shown = kinds.slice(0, AT_HAND);
  const further = kinds.slice(AT_HAND);
  const isFurther = further.includes(current);
  const last = isFurther ? current : further.find((kind) => kind === lastFurther(what.family));
  const isChanged = willChange(row, desk);
  const choose = (to: string | null) => change({ do: "end", ids: [id], to });
  const chooseFurther = (to: string | null) => {
    if (to) noteFurther(what.family, to);
    choose(to);
  };
  const still = what.stills?.find((kind) => kinds.includes(kind));
  const moving = what.moves?.find((kind) => kinds.includes(kind));
  const stillsOf = (way: Way, to = still!) => () => {
    choose(to);
    change({ do: "stills", id, stills: { ...BEST_ONE, way } });
  };
  const { best, several, sheet, moves, readable, arrange, names, hide } = words.jobs;
  const jobs: Choice[] = [
    ...(still ? [{ ...best, act: stillsOf("one") }, { ...several, act: stillsOf("several") }, { ...sheet, act: stillsOf("sheet") }].map((job) => ({ ...job, ending: still, note: ending(still) })) : []),
    ...(moving ? [{ ...moves, act: stillsOf("moving", moving), ending: moving, note: ending(moving) }] : []),
    ...(what.ending === "pdf" && desk.rows.length === 1 ? [{ ...readable, act: () => toPages(true) }, { ...arrange, act: () => toPages() }].map((job) => ({ ...job, ending: what.ending, note: words.pages })) : []),
    ...(canBeBound(row) ? [{ ...hide, act: toHiding, ending: "pdf", note: ending("pdf") }] : []),
    { ...names, act: toNames, ending: what.ending, note: words.naming.suggest },
    ...shown.map((kind) => ({ ending: kind, told: plain(kind), note: purpose(kind, what.family, what.ending) })),
  ];
  const isTouchable = canBeTouched(row, desk);
  const many = isTouchable ? row.touch.times : 1;
  const photo = canBeCut(row, desk) ? measures?.size : null;
  const isShared = desk.allUnder !== null && desk.rows.length > 1;
  if (!canBecome(row)) return <p>{words.empty}</p>;
  return (
    <>
      <h2>{words.makeIt}<span role="status">{codeOf(row) ? words.codes[codeOf(row)!] : isWayBack ? words.recovery.back : (current === what.ending ? kept(row, desk) : null) ?? purpose(current, what.family, what.ending)}</span></h2>
      <div className="kinds" data-changed={isChanged || undefined}>
        <div className="joined">
          {shown.map((kind) => (
            <button key={kind} type="button" aria-pressed={kind === current} disabled={isBusy} onClick={() => choose(kind)}>{ending(kind)}</button>
          ))}
        </div>
        {further.length > 0 && (
          <div className="line">
            <span>{words.moreKinds}</span>
            <Picker
              label={last ? `${words.moreKinds}${words.marks.colon}${ending(last)}` : words.moreKinds} shown={last ? ending(last) : words.pickOne}
              look={`pick more${isFurther ? (isChanged ? " mark" : " chosen") : ""}`} current={isFurther ? current : undefined} isChanged={isChanged} isDisabled={isBusy}
              choices={further.map((kind) => ({ ending: kind, told: plain(kind), note: purpose(kind, what.family, what.ending) }))} hidden={jobs}
              choose={(to) => (to !== null && shown.includes(to) ? choose(to) : chooseFurther(to))}
            />
          </div>
        )}
      </div>
      {scan && <ScanFields row={row} desk={desk} scan={scan} isDisabled={isBusy} />}
      {what.lacking?.[1].includes(current) && <p className="note">{words.lacksProgram(what.lacking[0], ending(current))}</p>}
      {isOfFrames(row, desk) && <StillsFields bridge={bridge} row={row} canMove={canMove(row, desk)} isDisabled={isBusy} change={change} />}
      {isStanding(row, desk) && (
        <Beside
          bridge={bridge} name={words.beside.picture} is={(file) => canBeShown({ file })} wrong={words.beside.noPicture} path={row.still} isDisabled={isBusy}
          take={(file) => change({ do: "still", id, still: file?.path ?? null })}
        />
      )}
      {isTouchable && <TouchFields row={row} photo={measures?.size} isDisabled={isBusy} change={change} />}
      {photo && (
        <div className="line">
          <span>{words.dots}</span>
          <SizeField bridge={bridge} row={row} photo={photo} many={many} isDisabled={isBusy} change={change} />
        </div>
      )}
      {what.codes && what.codes.length > 0 && (
        <div className="line">
          <span>{words.codes.title}</span>
          <Picker
            label={words.codes.title} shown={row.code ? words.codes[row.code] : words.codes.none} look={row.code ? "pick more mark" : "pick more"} current={row.code} isChanged={row.code !== null} isDisabled={isBusy}
            choices={[{ ending: null, told: words.codes.none }, ...what.codes.map((code) => ({ ending: code, told: words.codes[code] }))]}
            choose={(code) => change({ do: "code", id, code: code as CodeSort | null })}
          />
        </div>
      )}
      {isSpoken(row, desk) && <VoiceField bridge={bridge} row={row} isDisabled={isBusy} change={change} />}
      {isDrawnOver(row, desk) && (
        <div className="line">
          <span>{words.colours.title}</span>
          <Picker
            label={words.colours.title} shown={row.colours ? String(row.colours) : words.colours.all} look={row.colours ? "pick more chosen" : "pick more"} current={row.colours ? String(row.colours) : null} isChanged={false} isDisabled={isBusy}
            choices={[{ ending: null, told: words.colours.all }, ...COLOURS.map((count) => ({ ending: String(count), told: String(count) }))]}
            choose={(count) => change({ do: "colours", id, colours: count === null ? null : Number(count) })}
          />
        </div>
      )}
      {canBeHeard(row, desk) && <CareField bridge={bridge} row={row} isDisabled={isBusy} change={change} />}
      {canPickSound(row, desk) && <SoundField row={row} desk={desk} isDisabled={isBusy} change={change} />}
      {canBeShortened(row, desk) && <StretchFields row={row} isDisabled={isBusy} change={change} />}
      {what.family === "video" && !isOfFrames(row, desk) && !isSound(current) && !canBeHeard(row, desk) && current !== "gif" && <SubtitleField bridge={bridge} row={row} desk={desk} isDisabled={isBusy} change={change} />}
      {canBeFitted(what) && (!isStill(row, desk) || isShared || row.under !== null) && (
        <div className="line">
          <span>{isShared ? words.allUnder : words.howBig}</span>
          <LimitField label={words.limitOf(name)} under={row.under ?? desk.allUnder} isDisabled={isBusy || isShared} change={(under) => change({ do: "limit", id, under })} />
        </div>
      )}
      {what.ending === "pdf" && desk.rows.length === 1 && (
        <div className="line">
          <span>{words.pages}</span>
          <button type="button" className="box" disabled={isBusy} onClick={() => toPages()}>{words.arrange}</button>
        </div>
      )}
      {what.ending === "pdf" && (
        <div className="line">
          <span>{words.hiding.title}</span>
          <button type="button" className="box" disabled={isBusy} onClick={toHiding}>{words.pickOne}</button>
        </div>
      )}
      {what.mends && (wanted === null || isRepaired(row)) && (
        <div className="line">
          <span>{words.mend.title}</span>
          <button type="button" className={isRepaired(row) ? "box mark" : "box"} aria-pressed={isRepaired(row)} disabled={isBusy} onClick={() => (isRepaired(row) ? choose(null) : change({ do: "mend", id }))}>{isRepaired(row) ? words.mend.set : words.mend.go}</button>
        </div>
      )}
      {canTell(row) && <Traces bridge={bridge} rows={[row]} isWanted={desk.wantsTraces} stuck={canBeCleaned(row, desk) ? undefined : current} isDisabled={isBusy} change={change} />}
      {canComeBack(row, desk) && !(row.recovery && row.state.is === "done") && (
        <div className="line">
          <span>{words.recovery.title}</span>
          <button type="button" className={row.recovery ? "box mark" : "box"} aria-pressed={row.recovery} disabled={isBusy} onClick={() => change({ do: "recovery", id, isWanted: !row.recovery })}>{row.recovery ? words.recovery.added : words.recovery.add}</button>
          {row.recovery && <small className="note">{words.recovery.says(ending(current), ending(what.ending))}</small>}
        </div>
      )}
      {photo && cut && isEnlarged({ ...cut, size: sizeOf(cut, many) }, times(photo, many)) && <p className="note">{words.enlarged}</p>}
    </>
  );
}
