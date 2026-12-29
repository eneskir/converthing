import { Field } from "./Field.tsx";
import { read } from "./size.ts";
import { limit, size, words } from "./words.ts";

interface Props {
  label: string;
  under: number | null;
  isDisabled: boolean;
  change: (under: number | null) => void;
}

const EXAMPLE = 20e6;

/** Nothing written means no limit. */
export function LimitField({ label, under, isDisabled, change }: Props) {
  return (
    <Field
      label={label} value={under === null ? "" : limit(under)} rest={words.noLimit} example={size(EXAMPLE)} wrong={words.wrongSize} isDisabled={isDisabled}
      canBe={(text) => read(text) !== null} take={(text) => { change(read(text)); return true; }}
    />
  );
}
