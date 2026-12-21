import type { ReactNode } from "react";
import type { LeadCounts } from "../api/types/LeadCounts";
import type { Status } from "../api/types/Status";
import { STATUSES, statusLabel } from "./labels";

const CHIP = "rounded-full border px-3 py-1 text-sm";
const PRESSED = "border-neutral-900 bg-neutral-900 text-white";
const UNPRESSED = "border-neutral-300";
const UNREACHABLE = "disabled:opacity-50";

/** The statuses as chips, one of them pressed. On the inbox each chip also
 * says how many of the seller's leads are in it: a count of the whole inbox,
 * which the API gives whatever the list is filtered to, and All is there,
 * pressed when no status is. On a card there are no counts and no All, since
 * a lead is in one status, never in none; the chip pressed is the lead's. */
export function StatusChips({
  counts,
  status,
  onChoose,
  disabled = false,
}: {
  counts?: LeadCounts;
  status: Status | null;
  onChoose: (status: Status | null) => void;
  /** Out of reach while a change is on its way, so that one is sent. */
  disabled?: boolean;
}) {
  const every =
    counts === undefined
      ? 0
      : Object.values(counts).reduce((sum, count) => sum + count, 0);

  return (
    <fieldset className="flex flex-wrap gap-2">
      <legend className="sr-only">
        {counts === undefined ? "Status" : "Filter by status"}
      </legend>
      {counts !== undefined && (
        <Chip
          pressed={status === null}
          disabled={disabled}
          onClick={() => onChoose(null)}
        >
          All {every}
        </Chip>
      )}
      {STATUSES.map((each) => (
        <Chip
          key={each}
          pressed={status === each}
          disabled={disabled}
          onClick={() => onChoose(each)}
        >
          {statusLabel(each)}
          {counts === undefined ? "" : ` ${counts[each]}`}
        </Chip>
      ))}
    </fieldset>
  );
}

function Chip({
  pressed,
  disabled,
  onClick,
  children,
}: {
  pressed: boolean;
  disabled: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-pressed={pressed}
      disabled={disabled}
      onClick={onClick}
      className={`${CHIP} ${pressed ? PRESSED : UNPRESSED} ${UNREACHABLE}`}
    >
      {children}
    </button>
  );
}
