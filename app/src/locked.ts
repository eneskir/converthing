import type { News } from "./bridge.ts";
import type { Row, State } from "./rows.ts";

/** What somebody typed to open a file: empty before that, and null for a file that opens without. It lives in the list alone. */
export type Password = string | null;

/** A lock can show only when the file is read, and is known from then on. */
export const passwordAfter = (password: Password, news: News | undefined): Password =>
  password ?? (news?.is === "failed" && news.why.word === "lockedArchive" ? "" : null);

/** What a list that was emptied keeps of it: that there is one to type. */
export const forgotten = <One extends { password: Password }>(row: One): One => ({ ...row, password: row.password === null ? null : "" });

export const isRefused = (state: State): boolean => state.is === "failed" && state.why.word === "wrongPassword";

/** Whether nothing can come of it before somebody types a password, or another one. */
export const isShut = ({ password, state }: Row): boolean =>
  password === "" || isRefused(state) || (state.is === "failed" && state.why.word === "lockedArchive");
