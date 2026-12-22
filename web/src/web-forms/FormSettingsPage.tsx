import { useCallback, useEffect, useState } from "react";
import { api, asApiError } from "../api/client";
import type { FormSettings } from "../api/types/FormSettings";

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white disabled:opacity-50";
const MUTED = "text-neutral-600 text-sm";

/** How the last reading of the form went. */
type Reading = "loading" | "failed" | "shown";

/** The form's link, composed from the browser's own origin and the path the
 * server gives: the address this very page is served from. */
function linkOf(form: FormSettings): string {
  return new URL(form.path, window.location.origin).href;
}

/** `/settings/form`: the seller's lead form, in the frame every page of a
 * seller's has. The form's link, to open and to copy; and whether the form
 * is on, shown here as soon as the server has switched it. Opening this
 * page is what makes the form, the first time. */
export function FormSettingsPage() {
  const [form, setForm] = useState<FormSettings | null>(null);
  const [reading, setReading] = useState<Reading>("loading");
  const [switching, setSwitching] = useState(false);
  const [switchRefusal, setSwitchRefusal] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [copyRefused, setCopyRefused] = useState(false);

  // `read` is its own function, stable, so that the effect and "Try again"
  // ask the same way.
  const read = useCallback(() => {
    let current = true;
    api.get<FormSettings>("/api/form").then(
      (form) => {
        if (current) {
          setForm(form);
          setReading("shown");
        }
      },
      () => {
        if (current) {
          setReading("failed");
        }
      },
    );
    return () => {
      current = false;
    };
  }, []);

  useEffect(() => read(), [read]);

  // The reading that failed has answered, so nothing older can overtake the
  // one this asks for.
  function readAgain() {
    setReading("loading");
    read();
  }

  async function switchTo(enabled: boolean) {
    if (form === null || switching || enabled === form.enabled) {
      return;
    }
    setSwitching(true);
    setSwitchRefusal(null);
    try {
      await api.patch("/api/form", { enabled });
      // The server says only that the form is switched now, so its state is
      // the one asked for, from here on.
      setForm((current) =>
        current === null ? current : { ...current, enabled },
      );
    } catch (error) {
      setSwitchRefusal(asApiError(error).message);
    }
    setSwitching(false);
  }

  async function copyLink() {
    if (form === null) {
      return;
    }
    setCopied(false);
    setCopyRefused(false);
    try {
      await navigator.clipboard.writeText(linkOf(form));
      setCopied(true);
    } catch {
      // The browser refused, or has no clipboard at all: a page outside a
      // secure context has none. The link stays on the page to copy by hand.
      setCopyRefused(true);
    }
  }

  if (form === null) {
    return (
      <>
        <h1 className="font-semibold text-2xl tracking-tight">Lead form</h1>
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
      </>
    );
  }

  const link = linkOf(form);

  return (
    <>
      <h1 className="font-semibold text-2xl tracking-tight">Lead form</h1>

      <section className="flex flex-col gap-4">
        <h2 className="font-medium text-lg">Your link</h2>
        <a href={link} className="break-all underline underline-offset-4">
          {link}
        </a>
        <button type="button" onClick={copyLink} className={BUTTON}>
          Copy link
        </button>
        {copied && (
          <p role="status" className={MUTED}>
            Copied
          </p>
        )}
        {copyRefused && (
          <p role="alert" className="text-red-700 text-sm">
            Could not copy the link. Press and hold the link to copy it.
          </p>
        )}
      </section>

      <section className="flex flex-col gap-4 border-t border-neutral-200 pt-4">
        <h2 className="font-medium text-lg">On or off</h2>
        <p role="status" className={MUTED}>
          {form.enabled
            ? "The form is on. Anyone with the link can fill it in."
            : "The form is off. Its link shows a page that is not found."}
        </p>
        <button
          type="button"
          onClick={() => switchTo(!form.enabled)}
          disabled={switching}
          className={BUTTON}
        >
          {form.enabled ? "Turn off" : "Turn on"}
        </button>
        {switchRefusal !== null && (
          <p role="alert" className="text-red-700 text-sm">
            {switchRefusal}
          </p>
        )}
      </section>
    </>
  );
}
