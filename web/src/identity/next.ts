/** The longest a `next` path can be and still be kept, as on the server. */
const NEXT_MAX_CHARS = 200;

/**
 * `next` when it is a path on this origin, and null for anything else. A
 * link's `next` and a redirect's are anyone's to write, and a path that
 * starts with a second slash, or with a backslash which a browser reads as
 * one, would leave for another site. The server keeps this rule when it
 * stores a `next`; this is the check again, at the last moment before the
 * browser goes there.
 */
export function safeNext(raw: string | null | undefined): string | null {
  if (raw === null || raw === undefined) {
    return null;
  }
  const rest = raw.slice(1);
  const safe =
    raw.startsWith("/") &&
    raw.length <= NEXT_MAX_CHARS &&
    !rest.startsWith("/") &&
    !rest.startsWith("\\");
  return safe ? raw : null;
}
