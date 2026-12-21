import type { Source } from "../api/types/Source";
import type { Status } from "../api/types/Status";

/** The statuses in the order a lead moves through them, which is the order
 * their chips sit in. */
export const STATUSES: readonly Status[] = [
  "new",
  "contacted",
  "qualified",
  "won",
  "lost",
];

const STATUS_LABELS: Record<Status, string> = {
  new: "New",
  contacted: "Contacted",
  qualified: "Qualified",
  won: "Won",
  lost: "Lost",
};

const SOURCE_LABELS: Record<Source, string> = {
  web_form: "Web form",
  meta_lead_ad: "Meta lead ad",
};

/** The word a page shows for what the API stores as a name. */
export function statusLabel(status: Status): string {
  return STATUS_LABELS[status];
}

export function sourceLabel(source: Source): string {
  return SOURCE_LABELS[source];
}
