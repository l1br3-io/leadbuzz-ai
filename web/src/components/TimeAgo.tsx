const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const WEEK = 7 * DAY;

/** How long ago `at` was, for a seller reading at a glance: "just now",
 * "5 min ago", "3 h ago", "2 d ago"; from a week on, the date. A time ahead
 * of this clock is a clock that disagrees, and is "just now" too. It is said
 * as the page draws it, and stays said until the page draws again. */
export function TimeAgo({ at }: { at: string }) {
  const when = new Date(at);
  return <time dateTime={when.toISOString()}>{ago(when)}</time>;
}

function ago(when: Date): string {
  const elapsed = Date.now() - when.getTime();
  if (elapsed < MINUTE) {
    return "just now";
  }
  if (elapsed < HOUR) {
    return `${Math.floor(elapsed / MINUTE)} min ago`;
  }
  if (elapsed < DAY) {
    return `${Math.floor(elapsed / HOUR)} h ago`;
  }
  if (elapsed < WEEK) {
    return `${Math.floor(elapsed / DAY)} d ago`;
  }
  return new Intl.DateTimeFormat(undefined, { dateStyle: "medium" }).format(
    when,
  );
}
