import type { FileInfo } from "./bridge.ts";

/** Which part of a file its name comes from. */
export type Source = "title" | "artistAndTitle" | "taken" | "heading" | "largest" | "bill" | "date";

export interface Proposal {
  /** With its ending. */
  name: string;
  source: Source;
  texts: string[];
}

/** What was found in a file: a name, or null when there is none in it. */
export interface Found {
  path: string;
  proposal: Proposal | null;
}

export interface Naming {
  found: Record<string, Proposal | null>;
  /** What somebody wrote instead, without the ending. */
  typed: Record<string, string>;
  /** Files that stay as they are. */
  out: string[];
  /** Why a file kept its old name. */
  failed: Record<string, string>;
  isWorking: boolean;
}

export const EMPTY_NAMING: Naming = { found: {}, typed: {}, out: [], failed: {}, isWorking: false };

export type NamingAct =
  | { do: "open" }
  | { do: "found"; found: Found }
  | { do: "type"; path: string; text: string }
  /** An empty name is none, so what was found comes back. */
  | { do: "leave"; path: string }
  | { do: "takeOff"; path: string }
  | { do: "begin" }
  | { do: "over"; failed: Record<string, string> };

const without = <T>(all: Record<string, T>, path: string): Record<string, T> => Object.fromEntries(Object.entries(all).filter(([key]) => key !== path));

export function actNaming(naming: Naming, action: NamingAct): Naming {
  switch (action.do) {
    case "open":
      return EMPTY_NAMING;
    case "found":
      return { ...naming, found: { ...naming.found, [action.found.path]: action.found.proposal } };
    case "type":
      return { ...naming, typed: { ...naming.typed, [action.path]: action.text }, failed: without(naming.failed, action.path) };
    case "leave":
      return naming.typed[action.path]?.trim() === "" ? { ...naming, typed: without(naming.typed, action.path) } : naming;
    case "takeOff":
      return { ...naming, out: [...naming.out, action.path] };
    case "begin":
      return { ...naming, isWorking: true, failed: {} };
    case "over":
      return { ...naming, isWorking: false, failed: action.failed };
  }
}

/** What Windows lets no name have. */
const FORBIDDEN = /[\\/:*?"<>|\u0000-\u001f]/g;
export const allowed = (name: string): string => name.replace(FORBIDDEN, "");

const cut = (name: string): [string, string] => {
  const dot = name.lastIndexOf(".");
  return dot < 0 ? [name, ""] : [name.slice(0, dot), name.slice(dot + 1)];
};

export interface Named {
  stem: string;
  ending: string;
  isNew: boolean;
}

/** The name a file will have. */
export function nameOf({ path, name, ending }: Pick<FileInfo, "path" | "name" | "ending">, { found, typed }: Naming): Named {
  const [stem, own] = found[path] ? cut(found[path].name) : [name, ending];
  const wanted = typed[path] ?? stem;
  const isNew = wanted.trim() !== "" && (wanted.trim() !== name || own !== ending);
  return { stem: wanted, ending: own, isNew };
}

export const whole = ({ stem, ending }: Pick<Named, "stem" | "ending">): string => (ending ? `${stem.trim()}.${ending}` : stem.trim());

export interface Rename {
  path: string;
  name: string;
}

/** The files that get a new name, with it. */
export const renames = (files: FileInfo[], naming: Naming): Rename[] =>
  files.map((file) => ({ file, named: nameOf(file, naming) })).filter(({ named }) => named.isNew).map(({ file, named }) => ({ path: file.path, name: whole(named) }));
