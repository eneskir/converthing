import { Field } from "./Field.tsx";
import { LimitField } from "./LimitField.tsx";
import { type act, canBeFitted, type Desk } from "./rows.ts";
import { read } from "./size.ts";
import { limit, size, words } from "./words.ts";

/** The size limit of the chosen files: each gets it for itself. A limit of the whole list stands as it is. */
export function ChosenLimit({ desk, change }: { desk: Desk; change: React.Dispatch<Parameters<typeof act>[1]> }) {
  const rows = desk.rows.filter(({ file }) => file.what && canBeFitted(file.what));
  const isBusy = desk.underWay !== null;
  if (rows.length === 0) return null;
  if (desk.allUnder !== null) {
    return (
      <section className="line">
        <span>{words.allUnder}</span>
        <LimitField label={words.allUnder} under={desk.allUnder} isDisabled change={() => undefined} />
      </section>
    );
  }
  const first = rows[0]!.under;
  const isMixed = rows.some((row) => row.under !== first);
  const take = (text: string) => {
    const under = read(text);
    rows.forEach(({ id }) => change({ do: "limit", id, under }));
    return true;
  };
  return (
    <section className="line">
      <span>{words.howBig}</span>
      <Field
        label={words.howBig} value={isMixed || first === null ? "" : limit(first)} rest={isMixed ? words.mixed : words.noLimit} example={size(20e6)} wrong={words.wrongSize} isDisabled={isBusy}
        canBe={(text) => read(text) !== null} take={take}
      />
    </section>
  );
}
