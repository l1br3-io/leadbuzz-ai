import { useState } from "react";
import { asApiError } from "../api/client";
import type { Note } from "../api/types/Note";
import type { TimelineItem } from "../api/types/TimelineItem";
import { Tag } from "../components/Tag";
import { TimeAgo } from "../components/TimeAgo";
import { sourceLabel, statusLabel } from "./labels";
import { NoteComposer } from "./NoteComposer";

const BUTTON =
  "rounded-md border border-neutral-300 px-3 py-1 font-medium text-sm disabled:opacity-50";
const MUTED = "text-neutral-600 text-sm";

/** What happened to a lead, in time order, the arrival first: where it came
 * from, each change of its status, and its notes. The seller's own notes are
 * rewritten and deleted from their entry. A note of the app's, the record of
 * what the person sent again, is left as it was written. */
export function Timeline({
  items,
  onSave,
  onDelete,
}: {
  items: TimelineItem[];
  /** Sends a note as it is rewritten. Rejects when the server would not take it. */
  onSave: (note: Note, body: string) => Promise<void>;
  /** Sends for a note to go. Rejects when the server would not. */
  onDelete: (note: Note) => Promise<void>;
}) {
  // The note being rewritten, and the one being sent for, while each is.
  const [rewriting, setRewriting] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  // Why the server would not send for a note, said under that note.
  const [refusal, setRefusal] = useState<{
    id: string;
    message: string;
  } | null>(null);

  async function remove(note: Note) {
    if (removing !== null) {
      return;
    }
    setRemoving(note.id);
    setRefusal(null);
    try {
      await onDelete(note);
    } catch (error) {
      setRefusal({ id: note.id, message: asApiError(error).message });
    }
    setRemoving(null);
  }

  return (
    <section className="flex flex-col gap-2">
      <h2 className="font-medium text-lg">Timeline</h2>
      <ol className="flex flex-col gap-3">
        {items.map((item) => (
          <li
            key={item.kind === "note" ? item.id : `${item.kind} ${item.at}`}
            className="flex flex-col gap-1 border-b border-neutral-200 pb-3 last:border-b-0"
          >
            <Entry item={item} />
            {item.kind === "note" &&
              item.author === "seller" &&
              (rewriting === item.id ? (
                <NoteComposer
                  initial={item.body}
                  submitLabel="Save"
                  onCancel={() => setRewriting(null)}
                  onSaved={() => setRewriting(null)}
                  onSubmit={async (body) => {
                    await onSave(item, body);
                  }}
                />
              ) : (
                <>
                  <div className="flex gap-2">
                    <button
                      type="button"
                      onClick={() => setRewriting(item.id)}
                      disabled={removing !== null}
                      className={BUTTON}
                    >
                      Edit
                    </button>
                    <button
                      type="button"
                      onClick={() => remove(item)}
                      disabled={removing !== null}
                      className={BUTTON}
                    >
                      Delete
                    </button>
                  </div>
                  {refusal !== null && refusal.id === item.id && (
                    <p role="alert" className="text-red-700 text-sm">
                      {refusal.message}
                    </p>
                  )}
                </>
              ))}
          </li>
        ))}
      </ol>
    </section>
  );
}

/** One entry: what happened, and how long ago. */
function Entry({ item }: { item: TimelineItem }) {
  return (
    <>
      {item.kind === "arrived" && (
        <p>
          Arrived from {sourceLabel(item.source)}
          {item.campaign !== null && (
            <>
              {" "}
              <Tag>{item.campaign}</Tag>
            </>
          )}
        </p>
      )}
      {item.kind === "status" && (
        <p>
          Moved from {statusLabel(item.from)} to {statusLabel(item.to)}
        </p>
      )}
      {item.kind === "note" && (
        <p className="whitespace-pre-wrap">
          {item.author === "system" && <Tag>Sent again</Tag>} {item.body}
        </p>
      )}
      <p className={MUTED}>
        <TimeAgo at={item.at} />
      </p>
    </>
  );
}
