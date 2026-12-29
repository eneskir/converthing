/** The name at the end of a path. */
export const lastPart = (path: string): string => path.split(/[/\\]/).findLast((part) => part !== "") ?? path;

export const folderOf = (path: string): string => path.slice(0, -lastPart(path).length).replace(/[/\\]+$/, "");
