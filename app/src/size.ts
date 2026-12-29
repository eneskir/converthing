/** A megabyte is a million bytes, as in the converter. */
const UNITS = { G: 1e9, M: 1e6, K: 1e3 } as const;

export function told(bytes: number, language: string): string {
  // French counts in «octets».
  const byte = language === "fr" ? "o" : "B";
  const number = (value: number, digits: number) =>
    value.toLocaleString(language, { minimumFractionDigits: 0, maximumFractionDigits: digits, useGrouping: false });
  if (bytes >= UNITS.G) return `${number(bytes / UNITS.G, 2)} G${byte}`;
  if (bytes >= UNITS.M) return `${number(bytes / UNITS.M, 1)} M${byte}`;
  return `${Math.ceil(bytes / UNITS.K)} K${byte}`;
}

/** A limit so that reading it gives the same bytes again; `told` may round it. */
export function exact(bytes: number, language: string): string {
  const short = told(bytes, language);
  if (read(short) === bytes) return short;
  const [name, unit] = Object.entries(UNITS).find(([, unit]) => bytes >= unit) ?? ["K", UNITS.K];
  return `${(bytes / unit).toLocaleString(language, { maximumFractionDigits: 9, useGrouping: false })} ${name}${language === "fr" ? "o" : "B"}`;
}

/** Reads «20», «20 mb», «20 Mo» or «1,5 GB»; a number alone counts as megabytes. */
export function read(text: string): number | null {
  const found = /^\s*(\d+(?:[.,]\d+)?)\s*([kmg][bo]?)?\s*$/i.exec(text);
  if (!found) return null;
  const unit = (found[2]?.[0]?.toUpperCase() ?? "M") as keyof typeof UNITS;
  // 1.005 times a million is a little less than it should be.
  const bytes = Math.floor(Number((Number(found[1]!.replace(",", ".")) * UNITS[unit]).toFixed(3)));
  return bytes > 0 ? bytes : null;
}

export function length(seconds: number): { hours: number; minutes: number; seconds: number } {
  const whole = Math.round(seconds);
  return { hours: Math.floor(whole / 3600), minutes: Math.floor((whole % 3600) / 60), seconds: whole % 60 };
}
