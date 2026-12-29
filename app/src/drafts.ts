import { createContext, useContext, useEffect } from "react";

/** How many fields hold a text that means nothing. Nothing begins until each is right or taken back. */
export const Drafts = createContext<{ wrong: number; tell: (by: 1 | -1) => void }>({ wrong: 0, tell: () => undefined });

export const useHasWrong = (): boolean => useContext(Drafts).wrong > 0;

export function useTellWrong(isWrong: boolean) {
  const { tell } = useContext(Drafts);
  useEffect(() => {
    if (!isWrong) return undefined;
    tell(1);
    return () => tell(-1);
  }, [isWrong, tell]);
}
