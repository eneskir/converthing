import type { Bridge } from "./bridge.ts";
import { type Dots, read, resized, sizeOf, told } from "./cut.ts";
import { Field } from "./Field.tsx";
import type { act, Row } from "./rows.ts";
import { words } from "./words.ts";

interface Props {
  bridge: Bridge;
  row: Row;
  photo: Dots;
  /** How many times as large the picture is made first. */
  many: number;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

/** How large the picture becomes. Nothing written means as large as it is. The rules of a form can be pasted here whole. */
export function SizeField({ bridge, row: { id, file, cut }, photo, many, isDisabled, change }: Props) {
  const take = async (text: string) => {
    if (text === "") return change({ do: "cut", id, cut: null }), true;
    const size = read(text);
    if (size) return change({ do: "cut", id, cut: resized(cut, photo, size) }), true;
    change({ do: "reading", id, isRead: true });
    const form = await bridge.form(file.path, text, photo).catch(() => null);
    if (form) change({ do: "form", id, form, rules: text });
    change({ do: "reading", id, isRead: false });
    return form !== null;
  };
  return (
    <Field
      label={words.dotsOf(file.name)} value={cut ? told(sizeOf(cut, many)) : ""} rest={words.original} example="1200 × 800" wrong={words.wrongDots} isDisabled={isDisabled}
      canBe={(text) => read(text) !== null || /\d\D+\d/.test(text)} take={take}
    />
  );
}
