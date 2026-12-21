import { useId, useState, type FormEvent } from "react";
import { type ApiError, asApiError } from "../api/client";

/** The most characters a note has, once trimmed, as the server has it. */
const NOTE_MAX_CHARS = 2000;

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white disabled:opacity-50";
const OUTLINE =
  "w-fit rounded-md border border-neutral-300 px-4 py-2 font-medium text-sm disabled:opacity-50";
const INPUT = "rounded-md border border-neutral-300 px-3 py-2 text-base";

/** A note as it is written: its body and the way to send it. Adding a note
 * leaves the form empty once the server has it; rewriting one starts from
 * what it says, and has the way back to it as it was. When the server would
 * not take the note, its reason is said here and what was typed stays. */
export function NoteComposer({
  initial = "",
  submitLabel,
  onCancel,
  onSubmit,
  onSaved,
}: {
  /** What the note says now, when it is being rewritten. */
  initial?: string;
  submitLabel: string;
  /** Leaves a rewrite. A new note has nothing to leave. */
  onCancel?: () => void;
  /** Sends the body, trimmed. Rejects when the server would not take it. */
  onSubmit: (body: string) => Promise<void>;
  /** Called once the server has the note. */
  onSaved?: () => void;
}) {
  const id = useId();
  const [body, setBody] = useState(initial);
  const [sending, setSending] = useState(false);
  const [failure, setFailure] = useState<ApiError | null>(null);

  async function send(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (sending || body.trim() === "") {
      return;
    }
    setSending(true);
    setFailure(null);
    try {
      await onSubmit(body.trim());
      setBody("");
      onSaved?.();
    } catch (error) {
      setFailure(asApiError(error));
    }
    setSending(false);
  }

  return (
    <form onSubmit={send} className="flex flex-col gap-2">
      <label htmlFor={id} className="flex flex-col gap-1 text-sm">
        Note
        <textarea
          id={id}
          rows={3}
          maxLength={NOTE_MAX_CHARS}
          value={body}
          onChange={(event) => setBody(event.target.value)}
          className={INPUT}
        />
      </label>
      {failure !== null && (
        <p role="alert" className="text-red-700 text-sm">
          {failure.message}
        </p>
      )}
      <div className="flex gap-2">
        <button
          type="submit"
          disabled={sending || body.trim() === ""}
          className={BUTTON}
        >
          {submitLabel}
        </button>
        {onCancel !== undefined && (
          <button
            type="button"
            onClick={onCancel}
            disabled={sending}
            className={OUTLINE}
          >
            Cancel
          </button>
        )}
      </div>
    </form>
  );
}
