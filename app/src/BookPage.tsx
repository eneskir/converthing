import { useRef } from "react";

import { type Book, type BookAct, BOOKS } from "./book.ts";
import type { Bridge } from "./bridge.ts";
import { Icon } from "./Icon.tsx";
import { purpose } from "./Endings.tsx";
import { Leaves } from "./Leaves.tsx";
import { LimitField } from "./LimitField.tsx";
import { nameOf } from "./many.ts";
import { OneFile } from "./OneFile.tsx";
import type { act, Desk } from "./rows.ts";
import { paperIn, shownOf, usePictures, wantedOf } from "./usePictures.ts";
import { ending as inCapitals, words } from "./words.ts";

interface Props {
  bridge: Bridge;
  desk: Desk;
  change: React.Dispatch<Parameters<typeof act>[1]>;
  book: Book;
  changeBook: React.Dispatch<BookAct>;
  isReading: boolean;
  choose: () => void;
  bind: () => void;
  back: () => void;
}

/** As a sheet of A4, until the page is seen. */
const USUAL_RATIO = 1 / Math.SQRT2;

/** The pages of all files, and the one PDF or comic of them. */
export function BookPage({ bridge, desk, change, book, changeBook, isReading, choose, bind, back }: Props) {
  const { rows } = desk;
  const { leaves, ending } = book;
  const isBusy = book.state.is === "working";
  const list = useRef<HTMLUListElement>(null);
  const seen = usePictures(bridge, rows, list);
  const paper = paperIn(book, seen);
  const files = new Set(leaves.map(({ row }) => row)).size;
  return (
    <OneFile
      bridge={bridge} desk={desk} change={change} many={book} changeMany={changeBook} choose={choose} isReading={isReading} make={bind} back={back} list={list}
      title={words.oneBook(inCapitals(ending))} facts={words.pagesOf(leaves.length, files)} ending={ending} makes={words.makeBook(inCapitals(ending))} chosen={words.chosen(book.chosen.length)}
      grid={(
        <Leaves
          list={list} label={words.pages} look="leaves" rows={rows} many={book} change={changeBook}
          tell={(leaf, at, row) => ({
            wanted: wantedOf(leaf, row, book), picture: shownOf(leaf, book, seen), ratio: USUAL_RATIO, turns: leaf.turns,
            label: words.pageSays(at + 1, nameOf(row), leaf.number + 1, leaf.turns * 90),
            below: leaf.turns > 0 ? `${at + 1}${words.marks.comma}${leaf.turns * 90}°` : `${at + 1}`, isChanged: leaf.turns > 0,
          })}
        />
      )}
      forChosen={(
        <>
          <button type="button" className="act" onClick={() => changeBook({ do: "turn", by: -1 })}><Icon shape="left" />{words.turnLeft}</button>
          <button type="button" className="act" onClick={() => changeBook({ do: "turn", by: 1 })}><Icon shape="right" />{words.turnRight}</button>
          {paper && <button type="button" className="act" onClick={() => changeBook({ do: "leave", asItIs: paper === "straight" })}>{paper === "straight" ? words.leaveAsIs : words.straightenIt}</button>}
        </>
      )}
    >
      <h2>{words.makeIt}<span role="status">{purpose(ending, null)}</span></h2>
      <div className="kinds">
        <div className="joined">
          {BOOKS.map((kind) => (
            <button key={kind} type="button" aria-pressed={kind === ending} disabled={isBusy} onClick={() => changeBook({ do: "become", ending: kind })}>{inCapitals(kind)}</button>
          ))}
        </div>
      </div>
      {ending === "pdf" && (
        <div className="line">
          <span>{words.howBig}</span>
          <LimitField label={words.howBig} under={book.under} isDisabled={isBusy} change={(under) => changeBook({ do: "limit", under })} />
        </div>
      )}
      {leaves.some(({ row }) => rows.find(({ id }) => id === row)?.file.what?.canBeStraightened) && (
        <label className="tick"><input type="checkbox" disabled={isBusy} checked={book.straightens} onChange={(event) => changeBook({ do: "straighten", is: event.target.checked })} />{words.straighten}</label>
      )}
      {ending === "pdf" && <label className="tick"><input type="checkbox" disabled={isBusy} checked={book.searchable} onChange={(event) => changeBook({ do: "searchable", is: event.target.checked })} />{words.searchable}</label>}
    </OneFile>
  );
}
