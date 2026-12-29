import { Field } from "./Field.tsx";
import { read, told } from "./lasting.ts";
import { language, words } from "./words.ts";

interface Props {
  label: string;
  seconds: number | null;
  /** What is told in grey while nothing was chosen. */
  rest: string;
  isDisabled: boolean;
  change: (seconds: number | null) => void;
}

const EXAMPLE = 5;

/** A time, in seconds. */
export const lasts = (seconds: number, digits = 2): string => told(seconds, digits, language, words.time.s);

/** Nothing written means no time of its own. */
export function SecondsField({ label, seconds, rest, isDisabled, change }: Props) {
  return (
    <Field
      label={label} value={seconds === null ? "" : lasts(seconds)} rest={rest} example={lasts(EXAMPLE)} wrong={words.slides.wrong} isDisabled={isDisabled}
      canBe={(text) => read(text) !== null} take={(text) => { change(read(text)); return true; }}
    />
  );
}
