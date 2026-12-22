import { useCallback, useEffect, useState, type FormEvent } from "react";
import { useParams } from "react-router-dom";
import { api, asApiError } from "../api/client";
import type { FormPage } from "../api/types/FormPage";
import type { Submission } from "../api/types/Submission";
import { Page } from "../components/Page";

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white disabled:opacity-50";
const INPUT = "rounded-md border border-neutral-300 px-3 py-2 text-base";
const FIELD = "flex flex-col gap-1 text-sm";
const MUTED = "text-neutral-600 text-sm";
const PROBLEM = "text-red-700 text-sm";

const NAME_MAX_CHARS = 100;
const MESSAGE_MAX_CHARS = 2000;

/** The server's words for what is wrong with a submission: `leads`'s intake
 * and the form's submit. Said here first, so nothing is sent that it would
 * refuse. */
const BAD_NAME = "a name has 1 to 100 characters";
const BAD_PHONE = "Include the country code, for example +65 9123 4567";
const BAD_MESSAGE = "a message has at most 2000 characters";

/** How the last reading of the page went. */
type Reading = "loading" | "failed" | "missing" | "shown";

/** What the lead types. `company` is the honeypot: the page hides it, so
 * only a bot fills it, and the server drops a fill. */
type Draft = {
  name: string;
  phone: string;
  message: string;
  company: string;
};

/** What is wrong with a draft, in the server's words: `null` for a field
 * that is fine. */
type Problems = {
  name: string | null;
  phone: string | null;
  message: string | null;
};

/** A draft with nothing wrong with it. */
const NOTHING_WRONG: Problems = { name: null, phone: null, message: null };

/** `phone` as the app stores it, with what is not the number taken out:
 * spaces, dashes, dots, and brackets. Nothing else, so a number with no
 * country code is still without one. */
function normalizePhone(raw: string): string {
  return raw.replace(/[\s\-.[\]()]/g, "");
}

/** Whether `phone` is E.164: `+`, then 1 to 15 digits that do not start
 * with 0. */
function isE164(phone: string): boolean {
  return /^\+[1-9][0-9]{0,14}$/.test(phone);
}

/** How many characters `text` has, trimmed and counted one each, as the
 * server counts them. */
function chars(text: string): number {
  return Array.from(text.trim()).length;
}

/** What the server would refuse in `draft`, by field. */
function problemsOf(draft: Draft): Problems {
  const name = chars(draft.name);
  return {
    name: name >= 1 && name <= NAME_MAX_CHARS ? null : BAD_NAME,
    phone: isE164(normalizePhone(draft.phone)) ? null : BAD_PHONE,
    message: chars(draft.message) <= MESSAGE_MAX_CHARS ? null : BAD_MESSAGE,
  };
}

/** Whether the server would refuse any of `problems`' fields. */
function somethingWrong(problems: Problems): boolean {
  return (
    problems.name !== null ||
    problems.phone !== null ||
    problems.message !== null
  );
}

/** The limit's wait, in the words a lead reads: the seconds while they are
 * fewer than a minute, then whole minutes. The server always gives the
 * wait; a minute is the limit's length, for an answer that does not. */
function waitOf(retryAfter: number | null): string {
  const seconds = retryAfter ?? 60;
  if (seconds < 60) {
    return `Too many submissions from this address. Try again in ${seconds} second${seconds === 1 ? "" : "s"}.`;
  }
  const minutes = Math.ceil(seconds / 60);
  return `Too many submissions from this address. Try again in ${minutes} minute${minutes === 1 ? "" : "s"}.`;
}

/** `/f/:slug`: a seller's public form, for a lead on their phone and signed
 * out. The seller's name and three fields; what is wrong with them is said
 * before anything is sent, in the server's words; then the submit, carrying
 * this page view's id, and thanks. A link that no form is at, or whose form
 * is off, shows not found: the two are one answer. */
export function PublicFormPage() {
  const { slug = "" } = useParams();
  // Where this form's two routes are: the page's read, and the submit.
  const form = `/api/public/forms/${encodeURIComponent(slug)}`;
  const [page, setPage] = useState<FormPage | null>(null);
  const [reading, setReading] = useState<Reading>("loading");
  const [draft, setDraft] = useState<Draft>({
    name: "",
    phone: "",
    message: "",
    company: "",
  });
  // Nothing is called wrong until a send has been tried; from then on, a
  // field is checked as it changes, so its word goes as soon as it is fixed.
  const [tried, setTried] = useState(false);
  const [sending, setSending] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [sent, setSent] = useState(false);

  // `read` is its own function, stable, so that the effect and "Try again"
  // ask the same way.
  const read = useCallback(() => {
    let current = true;
    api.get<FormPage>(form).then(
      (page) => {
        if (current) {
          setPage(page);
          setReading("shown");
        }
      },
      (error: unknown) => {
        if (!current) {
          return;
        }
        // A link that no form is at is not a reading that failed: asked
        // again, it would answer the same.
        setReading(asApiError(error).status === 404 ? "missing" : "failed");
      },
    );
    return () => {
      current = false;
    };
  }, [form]);

  useEffect(() => read(), [read]);

  // The reading that failed has answered, so nothing older can overtake the
  // one this asks for.
  function readAgain() {
    setReading("loading");
    read();
  }

  function edit(field: keyof Draft, value: string) {
    setDraft((current) => ({ ...current, [field]: value }));
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (page === null || sending) {
      return;
    }
    setTried(true);
    if (somethingWrong(problemsOf(draft))) {
      return;
    }
    setSending(true);
    setRefusal(null);
    try {
      const { name, phone, message, company } = draft;
      const submission: Submission = {
        name,
        phone,
        message,
        company,
        submission_id: page.submission_id,
      };
      await api.post(`${form}/leads`, submission);
      setSent(true);
    } catch (error) {
      const failure = asApiError(error);
      if (failure.status === 404) {
        // The form was switched off while this page was open: its link is
        // one no form is at now, and says so from here on.
        setReading("missing");
      } else {
        // The limit is told in the wait it asks for; anything else in the
        // server's own words.
        setRefusal(
          failure.status === 429 ? waitOf(failure.retryAfter) : failure.message,
        );
      }
    }
    setSending(false);
  }

  if (reading === "missing") {
    return (
      <Page>
        <h1 className="font-semibold text-2xl tracking-tight">
          Form not found
        </h1>
        <p className={MUTED}>No form is at this address.</p>
      </Page>
    );
  }

  if (page === null) {
    return (
      <Page>
        {reading === "failed" ? (
          <>
            <p role="alert" className={MUTED}>
              Could not load the form.
            </p>
            <button type="button" onClick={readAgain} className={BUTTON}>
              Try again
            </button>
          </>
        ) : (
          <p role="status" className={MUTED}>
            Loading…
          </p>
        )}
      </Page>
    );
  }

  const problems = tried ? problemsOf(draft) : NOTHING_WRONG;

  return (
    <Page>
      <h1 className="font-semibold text-2xl tracking-tight">
        {page.seller_name}
      </h1>
      {sent ? (
        <div role="status" className="flex flex-col gap-1">
          <p className="font-medium">Thank you.</p>
          <p className={MUTED}>{page.seller_name} has your message.</p>
        </div>
      ) : (
        <>
          <p className={MUTED}>
            Leave a message with your name and number. It goes to{" "}
            {page.seller_name}.
          </p>
          <form onSubmit={submit} className="flex flex-col gap-4">
            {refusal !== null && (
              <p role="alert" className={PROBLEM}>
                {refusal}
              </p>
            )}
            <input
              type="text"
              name="company"
              tabIndex={-1}
              autoComplete="off"
              value={draft.company}
              onChange={(event) => edit("company", event.target.value)}
              hidden
            />
            <label htmlFor="name" className={FIELD}>
              Name
              <input
                id="name"
                autoComplete="name"
                aria-invalid={problems.name !== null}
                aria-describedby={
                  problems.name === null ? undefined : "name-problem"
                }
                value={draft.name}
                onChange={(event) => edit("name", event.target.value)}
                className={INPUT}
              />
            </label>
            {problems.name !== null && (
              <p id="name-problem" role="alert" className={PROBLEM}>
                {problems.name}
              </p>
            )}
            <label htmlFor="phone" className={FIELD}>
              Phone number
              <input
                id="phone"
                type="tel"
                inputMode="tel"
                autoComplete="tel"
                placeholder="+65 9123 4567"
                aria-invalid={problems.phone !== null}
                aria-describedby={
                  problems.phone === null ? undefined : "phone-problem"
                }
                value={draft.phone}
                onChange={(event) => edit("phone", event.target.value)}
                className={INPUT}
              />
            </label>
            {problems.phone !== null && (
              <p id="phone-problem" role="alert" className={PROBLEM}>
                {problems.phone}
              </p>
            )}
            <label htmlFor="message" className={FIELD}>
              Message (optional)
              <textarea
                id="message"
                rows={4}
                aria-invalid={problems.message !== null}
                aria-describedby={
                  problems.message === null ? undefined : "message-problem"
                }
                value={draft.message}
                onChange={(event) => edit("message", event.target.value)}
                className={INPUT}
              />
            </label>
            {problems.message !== null && (
              <p id="message-problem" role="alert" className={PROBLEM}>
                {problems.message}
              </p>
            )}
            <button type="submit" disabled={sending} className={BUTTON}>
              {sending ? "Sending…" : "Send"}
            </button>
          </form>
        </>
      )}
    </Page>
  );
}
