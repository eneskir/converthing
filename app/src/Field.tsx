import { useEffect, useId, useRef, useState } from "react";

import { useTellWrong } from "./drafts.ts";

interface Props {
  label: string;
  /** What holds now; empty when nothing was chosen. */
  value: string;
  /** What is told in grey while nothing was chosen, and while somebody is about to write. */
  rest: string;
  example: string;
  /** What is said of a text that means nothing here. */
  wrong: string;
  isDisabled: boolean;
  canBe: (text: string) => boolean;
  /** Says no to what turned out to mean nothing. An empty text takes the choice back. */
  take: (text: string) => boolean | Promise<boolean>;
}

/** A value to click on and write over. */
export function Field({ label, value, rest, example, wrong, isDisabled, canBe, take }: Props) {
  const id = useId();
  const [text, setText] = useState<string | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  const isWrong = text !== null && text.trim() !== "" && (text === refused || !canBe(text));
  const input = useRef<HTMLInputElement>(null);
  useTellWrong(isWrong && !isDisabled);
  // What was chosen elsewhere takes the place of a text that was left here.
  useEffect(() => { if (document.activeElement !== input.current) setText(null); }, [value]);
  const finish = async () => {
    // It stays to be mended.
    if (text === null || isWrong) return undefined;
    if (text === value || (await take(text.trim()))) return setText(null);
    setRefused(text);
  };
  return (
    <span className="size">
      <input
        ref={input}
        className={value === "" ? "limit" : "limit mark"}
        aria-label={label}
        aria-invalid={isWrong}
        aria-describedby={id}
        disabled={isDisabled}
        placeholder={text === null ? rest : example}
        value={text ?? value}
        onFocus={({ target }) => { setText(text ?? value); requestAnimationFrame(() => { if (document.activeElement === target) target.select(); }); }}
        onChange={(event) => setText(event.target.value)}
        onBlur={() => void finish()}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !isWrong) event.currentTarget.blur();
          if (event.key === "Escape") setText(null);
        }}
      />
      <small id={id} role="status">{isWrong && wrong}</small>
    </span>
  );
}
