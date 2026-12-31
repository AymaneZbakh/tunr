// Language codes as people read them ("es" → "Spanish").

const SPECIAL_LANGUAGES: Record<string, string> = { multi: "Multi-language", vostfr: "French subtitles", vost: "Subtitled", sub: "Subtitled", vo: "Original version" };

/** "es" → "Spanish"; codes no language name is known for stay as written. */
export function languageName(code: string): string {
  const lower = code.toLowerCase();
  const special = SPECIAL_LANGUAGES[lower];
  if (special) return special;
  try {
    const name = new Intl.DisplayNames(["en"], { type: "language" }).of(lower);
    if (name && name.toLowerCase() !== lower) return name;
  } catch {
    // Not a language code.
  }
  return code.toUpperCase();
}
