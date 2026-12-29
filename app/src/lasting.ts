const LONGEST = 24 * 3600;
const LEAST = 0.01;

/** With at most so many digits behind the point; `unit` is the short word for seconds. */
export const told = (seconds: number, digits: number, language: string, unit: string): string =>
  `${seconds.toLocaleString(language, { maximumFractionDigits: digits, useGrouping: false })} ${unit}`;

/** Reads «8», «8 sn», «1,5 s», «2 min» or «1:05»; a number alone counts as seconds. */
export function read(text: string): number | null {
  const found = /^\s*(?:(\d+):(?=[0-5]?\d(?:\D|$)))?(\d+(?:[.,]\d+)?)\s*(?:(s\p{L}*\.?|秒)|(m(?:in)?\.?|dk\.?|分钟?))?\s*$/iu.exec(text);
  if (!found) return null;
  const [, minutes, number, , isMinutes] = found;
  if (minutes && isMinutes) return null;
  const seconds = Number(minutes ?? 0) * 60 + Number(number!.replace(",", ".")) * (isMinutes ? 60 : 1);
  return seconds >= LEAST && seconds <= LONGEST ? seconds : null;
}
