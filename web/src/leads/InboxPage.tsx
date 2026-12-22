import { useCallback, useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { api } from "../api/client";
import type { LeadCounts } from "../api/types/LeadCounts";
import type { LeadItem } from "../api/types/LeadItem";
import type { LeadPage } from "../api/types/LeadPage";
import type { Status } from "../api/types/Status";
import { EmptyState } from "../components/EmptyState";
import { LeadListItem } from "./LeadListItem";
import { StatusChips } from "./StatusChips";

const SEARCH_PAUSE_MS = 300;

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white disabled:opacity-50";
const OUTLINE =
  "w-fit self-center rounded-md border border-neutral-300 px-4 py-2 font-medium text-sm disabled:opacity-50";
const INPUT = "rounded-md border border-neutral-300 px-3 py-2 text-base";
const MUTED = "text-neutral-600 text-sm";

/** What the list shows for the status and the search it was last asked with. */
type Showing =
  | { phase: "loading" }
  | { phase: "failed" }
  | { phase: "shown"; leads: LeadItem[]; nextCursor: string | null };

/** The page of the inbox to ask for: the first, or the one `cursor` names. */
function path(
  status: Status | null,
  term: string,
  cursor: string | null = null,
): string {
  const params = new URLSearchParams();
  if (status !== null) {
    params.set("status", status);
  }
  if (term !== "") {
    params.set("q", term);
  }
  if (cursor !== null) {
    params.set("cursor", cursor);
  }
  const query = params.toString();
  return query === "" ? "/api/leads" : `/api/leads?${query}`;
}

/** The inbox: the signed-in seller's leads, newest first, filtered by status
 * and by search, a page at a time. The count on each chip is the whole
 * inbox's, whatever the filter. The list does not change while the page is
 * open, so it is asked for again whenever the page comes back into view. */
export function InboxPage() {
  const [status, setStatus] = useState<Status | null>(null);
  const [typed, setTyped] = useState("");
  const [term, setTerm] = useState("");
  const [counts, setCounts] = useState<LeadCounts | null>(null);
  const [showing, setShowing] = useState<Showing>({ phase: "loading" });
  const [more, setMore] = useState<"idle" | "loading" | "failed">("idle");
  // The ask the list is waiting on. An answer to an earlier one, still on
  // its way, is left unread.
  const waitingOn = useRef(0);

  // A search is asked for once the typing pauses, not once a keystroke.
  useEffect(() => {
    const ask = setTimeout(() => setTerm(typed.trim()), SEARCH_PAUSE_MS);
    return () => clearTimeout(ask);
  }, [typed]);

  const ask = useCallback(() => {
    const mine = ++waitingOn.current;
    setMore("idle");
    setShowing({ phase: "loading" });
    api.get<LeadPage>(path(status, term)).then(
      (page) => {
        if (mine !== waitingOn.current) {
          return;
        }
        setCounts(page.counts);
        setShowing({
          phase: "shown",
          leads: page.leads,
          nextCursor: page.next_cursor,
        });
      },
      () => {
        if (mine !== waitingOn.current) {
          return;
        }
        setShowing({ phase: "failed" });
      },
    );
  }, [status, term]);

  useEffect(() => {
    ask();
  }, [ask]);

  // `visibilitychange` fires both ways, on hidden and on visible alike.
  useEffect(() => {
    const reload = () => {
      if (document.visibilityState === "visible") {
        ask();
      }
    };
    document.addEventListener("visibilitychange", reload);
    return () => document.removeEventListener("visibilitychange", reload);
  }, [ask]);

  function loadMore() {
    if (
      showing.phase !== "shown" ||
      showing.nextCursor === null ||
      more === "loading"
    ) {
      return;
    }
    const mine = waitingOn.current;
    setMore("loading");
    api.get<LeadPage>(path(status, term, showing.nextCursor)).then(
      (page) => {
        if (mine !== waitingOn.current) {
          return;
        }
        setCounts(page.counts);
        setShowing((current) =>
          current.phase === "shown"
            ? {
                ...current,
                leads: [...current.leads, ...page.leads],
                nextCursor: page.next_cursor,
              }
            : current,
        );
        setMore("idle");
      },
      () => {
        if (mine !== waitingOn.current) {
          return;
        }
        setMore("failed");
      },
    );
  }

  // Until the first page has answered there are no counts to filter by.
  if (counts === null) {
    return showing.phase === "failed" ? (
      <CouldNotLoad onRetry={ask} />
    ) : (
      <p role="status" className={MUTED}>
        Loading…
      </p>
    );
  }

  const filtered = status !== null || term !== "";

  return (
    <section aria-label="Inbox" className="flex flex-col gap-4">
      <StatusChips counts={counts} status={status} onChoose={setStatus} />
      <input
        type="search"
        aria-label="Search leads"
        placeholder="Name or phone number"
        value={typed}
        onChange={(event) => setTyped(event.target.value)}
        className={INPUT}
      />
      {showing.phase === "loading" && (
        <p role="status" className={MUTED}>
          Loading…
        </p>
      )}
      {showing.phase === "failed" && <CouldNotLoad onRetry={ask} />}
      {showing.phase === "shown" && showing.leads.length === 0 && (
        <EmptyState title={filtered ? "No matching leads" : "No leads yet"}>
          {filtered ? (
            "Try another search, or another status."
          ) : (
            <>
              Leads are listed here as they come in.{" "}
              <Link
                to="/settings/form"
                className="underline underline-offset-4"
              >
                Share your lead form
              </Link>{" "}
              to get your first.
            </>
          )}
        </EmptyState>
      )}
      {showing.phase === "shown" && showing.leads.length > 0 && (
        <ul className="flex flex-col gap-2">
          {showing.leads.map((lead) => (
            <LeadListItem key={lead.id} lead={lead} />
          ))}
        </ul>
      )}
      {showing.phase === "shown" && (
        <>
          {more === "failed" && (
            <p role="alert" className={MUTED}>
              The rest of the list did not load.
            </p>
          )}
          {showing.nextCursor !== null && (
            <button
              type="button"
              onClick={loadMore}
              disabled={more === "loading"}
              className={OUTLINE}
            >
              Load more
            </button>
          )}
        </>
      )}
    </section>
  );
}

function CouldNotLoad({ onRetry }: { onRetry: () => void }) {
  return (
    <>
      <p role="alert" className={MUTED}>
        Could not load the inbox.
      </p>
      <button type="button" onClick={onRetry} className={BUTTON}>
        Try again
      </button>
    </>
  );
}
