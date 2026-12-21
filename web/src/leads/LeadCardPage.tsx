import { useCallback, useEffect, useState } from "react";
import { useParams } from "react-router-dom";
import { api, asApiError } from "../api/client";
import type { LeadCard } from "../api/types/LeadCard";
import type { Note } from "../api/types/Note";
import type { Status } from "../api/types/Status";
import type { TimelineItem } from "../api/types/TimelineItem";
import { Tag } from "../components/Tag";
import { sourceLabel } from "./labels";
import { NoteComposer } from "./NoteComposer";
import { StatusChips } from "./StatusChips";
import { Timeline } from "./Timeline";

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white";
const MUTED = "text-neutral-600 text-sm";

/** How the last reading of the card went. */
type Reading = "loading" | "failed" | "missing" | "shown";

/** `/leads/:id`: one lead's card. */
export function LeadCardPage() {
  const { id } = useParams();

  // Keyed by the id, so that from one card to the next nothing of the first
  // stays: not its lead, and not a reading still on its way.
  return id === undefined ? <Missing /> : <Card key={id} id={id} />;
}

/** The lead's card: who they are and what they wrote, where they came from,
 * the status the seller moves them through, what happened to them, and the
 * seller's notes. A change of the status and a note are on the card as soon
 * as the server has them, where a reading of the card would put them. */
function Card({ id }: { id: string }) {
  const [card, setCard] = useState<LeadCard | null>(null);
  const [reading, setReading] = useState<Reading>("loading");
  const [changing, setChanging] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);

  // `read` is its own function, stable for the lead, so that the effect and
  // "Try again" ask the same way.
  const read = useCallback(() => {
    let current = true;
    api.get<LeadCard>(`/api/leads/${id}`).then(
      (card) => {
        if (current) {
          setCard(card);
          setReading("shown");
        }
      },
      (error: unknown) => {
        if (!current) {
          return;
        }
        // An address that is no lead of the seller's is not a reading that
        // failed: asked again, it would answer the same.
        setReading(asApiError(error).status === 404 ? "missing" : "failed");
      },
    );
    return () => {
      current = false;
    };
  }, [id]);

  useEffect(() => read(), [read]);

  // The reading that failed has answered, so nothing older can overtake the
  // one this asks for.
  function readAgain() {
    setReading("loading");
    read();
  }

  async function changeStatus(to: Status) {
    if (card === null || changing || to === card.status) {
      return;
    }
    setChanging(true);
    setRefusal(null);
    try {
      await api.patch(`/api/leads/${card.id}`, { status: to });
      // The server says only that the lead has the status now, so the event's
      // time is this clock's until the card is read again.
      const event: TimelineItem = {
        kind: "status",
        at: new Date().toISOString(),
        from: card.status,
        to,
      };
      setCard((current) =>
        current === null
          ? current
          : { ...current, status: to, timeline: [...current.timeline, event] },
      );
    } catch (error) {
      setRefusal(asApiError(error).message);
    }
    setChanging(false);
  }

  async function addNote(body: string) {
    const note = await api.post<Note>(`/api/leads/${id}/notes`, { body });
    setCard((current) =>
      current === null
        ? current
        : {
            ...current,
            timeline: [...current.timeline, { kind: "note", ...note }],
          },
    );
  }

  async function rewriteNote(note: Note, body: string) {
    const saved = await api.patch<Note>(`/api/leads/${id}/notes/${note.id}`, {
      body,
    });
    setCard((current) =>
      current === null
        ? current
        : {
            ...current,
            timeline: current.timeline.map((item) =>
              item.kind === "note" && item.id === note.id
                ? { kind: "note", ...saved }
                : item,
            ),
          },
    );
  }

  async function deleteNote(note: Note) {
    await api.delete(`/api/leads/${id}/notes/${note.id}`);
    setCard((current) =>
      current === null
        ? current
        : {
            ...current,
            timeline: current.timeline.filter(
              (item) => !(item.kind === "note" && item.id === note.id),
            ),
          },
    );
  }

  if (card === null || reading !== "shown") {
    if (reading === "missing") {
      return <Missing />;
    }
    if (reading === "failed") {
      return (
        <>
          <p role="alert" className={MUTED}>
            Could not load the lead.
          </p>
          <button type="button" onClick={readAgain} className={BUTTON}>
            Try again
          </button>
        </>
      );
    }
    return (
      <p role="status" className={MUTED}>
        Loading…
      </p>
    );
  }

  return (
    <>
      <h1 className="font-semibold text-2xl tracking-tight">{card.name}</h1>
      <p className="tabular-nums">{card.phone}</p>
      <div className="flex flex-wrap gap-1">
        <Tag>{sourceLabel(card.source)}</Tag>
        {card.campaign !== null && <Tag>{card.campaign}</Tag>}
      </div>
      <StatusChips
        status={card.status}
        onChoose={(to) => {
          if (to !== null) {
            changeStatus(to);
          }
        }}
        disabled={changing}
      />
      {refusal !== null && (
        <p role="alert" className="text-red-700 text-sm">
          {refusal}
        </p>
      )}
      <section className="flex flex-col gap-1">
        <h2 className="font-medium text-lg">Message</h2>
        {card.message === "" ? (
          <p className={MUTED}>No message.</p>
        ) : (
          <p className="whitespace-pre-wrap">{card.message}</p>
        )}
      </section>
      <Timeline
        items={card.timeline}
        onSave={rewriteNote}
        onDelete={deleteNote}
      />
      <NoteComposer submitLabel="Add note" onSubmit={addNote} />
    </>
  );
}

/** The card of an address that is no lead of the seller's, whoever else's it
 * is: the one answer another seller's lead gets. */
function Missing() {
  return (
    <>
      <h1 className="font-semibold text-2xl tracking-tight">Lead not found</h1>
      <p className={MUTED}>No lead is at this address.</p>
    </>
  );
}
