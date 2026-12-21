import { useEffect, useState, type FormEvent } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { type ApiError, api, asApiError } from "../api/client";
import type { LinkRequested } from "../api/types/LinkRequested";
import type { LinkUsed } from "../api/types/LinkUsed";
import { Page } from "../components/Page";
import { GoogleButton } from "./GoogleButton";
import { safeNext } from "./next";

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white disabled:opacity-50";

/** `/sign-in`: the form that asks for a link, or, when the address carries
 * a link's token, the one control that uses it. */
export function SignInPage() {
  const [searchParams] = useSearchParams();
  const navigate = useNavigate();

  // Read off the address once, and kept here only. The address bar stops
  // holding the link at once, so it is in no history entry and no copy of
  // the address; it lives on in this one component, and nowhere else.
  const [link] = useState(() => ({
    token: searchParams.get("token"),
    next: searchParams.get("next"),
  }));

  useEffect(() => {
    if (link.token !== null) {
      navigate("/sign-in", { replace: true });
    }
  }, [link.token, navigate]);

  if (link.token === null) {
    return <MagicLinkForm next={link.next} />;
  }
  return <MagicLinkConfirm token={link.token} next={link.next} />;
}

/** Asks for a link for an address. The server answers the same 202 for
 * every address it can send to, so the sent state says "check your email"
 * and nothing about an account. */
export function MagicLinkForm({ next }: { next: string | null }) {
  return (
    <Page>
      <h1 className="font-semibold text-2xl tracking-tight">Sign in</h1>
      <GoogleButton />
      <LinkRequestForm next={next} />
    </Page>
  );
}

type Attempt =
  | { state: "idle" }
  | { state: "sending" }
  | { state: "sent"; email: string }
  | { state: "failed"; error: ApiError };

function LinkRequestForm({ next }: { next: string | null }) {
  const [email, setEmail] = useState("");
  const [attempt, setAttempt] = useState<Attempt>({ state: "idle" });

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (attempt.state === "sending") {
      return;
    }
    setAttempt({ state: "sending" });
    try {
      const requested = await api.post<LinkRequested>("/api/auth/magic-link", {
        email,
        next: safeNext(next),
      });
      setAttempt({ state: "sent", email: requested.email });
    } catch (error) {
      setAttempt({ state: "failed", error: asApiError(error) });
    }
  }

  if (attempt.state === "sent") {
    return (
      <div role="status" className="flex flex-col gap-1">
        <p className="font-medium">Check your email</p>
        <p className="text-neutral-600 text-sm">
          A sign-in link for {attempt.email} is on its way. It expires in a few
          minutes and works once.
        </p>
      </div>
    );
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-4">
      {attempt.state === "failed" && (
        <p role="alert" className="text-red-700 text-sm">
          {failureText(attempt.error)}
        </p>
      )}
      <label htmlFor="email" className="flex flex-col gap-1 text-sm">
        Email
        <input
          id="email"
          type="email"
          autoComplete="email"
          required
          value={email}
          onChange={(event) => setEmail(event.target.value)}
          className="rounded-md border border-neutral-300 px-3 py-2 text-base"
        />
      </label>
      <button
        type="submit"
        disabled={attempt.state === "sending"}
        className={BUTTON}
      >
        {attempt.state === "sending" ? "Sending…" : "Send a sign-in link"}
      </button>
    </form>
  );
}

/** The one control of a link's page. The token is posted here and nowhere
 * else: a mail scanner that opens the link spends nothing, because nothing
 * is asked of the server until this is tapped. */
export function MagicLinkConfirm({
  token,
  next = null,
}: {
  token: string;
  next?: string | null;
}) {
  const navigate = useNavigate();
  const [posting, setPosting] = useState(false);
  const [failure, setFailure] = useState<ApiError | null>(null);

  async function continueSignIn() {
    if (posting) {
      return;
    }
    setPosting(true);
    setFailure(null);
    try {
      const used = await api.post<LinkUsed>("/api/auth/magic-link/verify", {
        token,
      });
      navigate(safeNext(used.next) ?? "/", { replace: true });
    } catch (error) {
      setPosting(false);
      setFailure(asApiError(error));
    }
  }

  // A link the server refused is spent or dead: asking for a new one is
  // the way on. A link whose request never arrived is neither, so the
  // control stays.
  const refused = failure !== null && failure.status !== 0;

  if (refused) {
    return (
      <Page>
        <h1 className="font-semibold text-2xl tracking-tight">Sign in</h1>
        <p role="alert" className="text-red-700 text-sm">
          {failureText(failure)}
        </p>
        <LinkRequestForm next={next} />
      </Page>
    );
  }

  return (
    <Page>
      <h1 className="font-semibold text-2xl tracking-tight">Sign in</h1>
      <p className="text-neutral-600 text-sm">
        Continue with the link you were sent.
      </p>
      {failure !== null && (
        <p role="alert" className="text-red-700 text-sm">
          {failureText(failure)}
        </p>
      )}
      <button
        type="button"
        onClick={continueSignIn}
        disabled={posting}
        className={BUTTON}
      >
        Continue
      </button>
    </Page>
  );
}

function failureText(error: ApiError): string {
  if (error.status === 429) {
    const seconds = error.retryAfter ?? 60;
    return seconds < 60
      ? `Too many requests. Try again in ${seconds} seconds.`
      : `Too many requests. Try again in ${Math.ceil(seconds / 60)} minutes.`;
  }
  return error.message;
}
