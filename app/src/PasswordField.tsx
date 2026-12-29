import { useId, useState } from "react";

import { Icon } from "./Icon.tsx";
import { isRefused } from "./locked.ts";
import type { act, Row } from "./rows.ts";
import { words } from "./words.ts";

interface Props {
  row: Row;
  isDisabled: boolean;
  change: React.Dispatch<Parameters<typeof act>[1]>;
}

/** What opens a locked file. Other files have none. */
export function PasswordField({ row: { id, password, state }, isDisabled, change }: Props) {
  const [field, told] = [useId(), useId()];
  const [isShown, setShown] = useState(false);
  if (password === null) return null;
  const isWrong = isRefused(state);
  const says = isShown ? words.hidePassword : words.showPassword;
  return (
    <>
      <h2>
        <label htmlFor={field}>{words.passwordField}</label>
        <span id={told} role="status" className="refused">{isWrong && words.why.wrongPassword}</span>
      </h2>
      <div className="field secret">
        {/* The browser under the page neither keeps nor checks what is typed here. */}
        <input
          id={field} type={isShown ? "text" : "password"} autoComplete="off" spellCheck={false} aria-invalid={isWrong} aria-describedby={told}
          disabled={isDisabled} value={password} onChange={(event) => change({ do: "password", id, password: event.target.value })}
        />
        <button type="button" className={isShown ? "full" : undefined} aria-label={says} title={says} disabled={isDisabled} onClick={() => setShown(!isShown)}><Icon shape="eye" /></button>
      </div>
    </>
  );
}
