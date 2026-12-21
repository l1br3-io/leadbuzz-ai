import type { ReactNode } from "react";
import type { LeadCounts } from "../api/types/LeadCounts";
import type { Status } from "../api/types/Status";
import { STATUSES, statusLabel } from "./labels";

const CHIP = "rounded-full border px-3 py-1 text-sm";
const PRESSED = "border-neutral-900 bg-neutral-900 text-white";
const UNPRESSED = "border-neutral-300";

/** The statuses as chips, each with how many of the seller's leads are in
 * it: a count of the whole inbox, which the API gives whatever the list is
 * filtered to. One chip is pressed, the one the list is filtered by; All is,
 * when it is not. */
export function StatusChips({
  counts,
  status,
  onChoose,
}: {
  counts: LeadCounts;
  status: Status | null;
  onChoose: (status: Status | null) => void;
}) {
  const every = Object.values(counts).reduce((sum, count) => sum + count, 0);

  return (
    <fieldset className="flex flex-wrap gap-2">
      <legend className="sr-only">Filter by status</legend>
      <Chip pressed={status === null} onClick={() => onChoose(null)}>
        All {every}
      </Chip>
      {STATUSES.map((each) => (
        <Chip
          key={each}
          pressed={status === each}
          onClick={() => onChoose(each)}
        >
          {statusLabel(each)} {counts[each]}
        </Chip>
      ))}
    </fieldset>
  );
}

function Chip({
  pressed,
  onClick,
  children,
}: {
  pressed: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-pressed={pressed}
      onClick={onClick}
      className={`${CHIP} ${pressed ? PRESSED : UNPRESSED}`}
    >
      {children}
    </button>
  );
}
