import { useState, type FormEvent } from "react";
import { useNavigate, useOutletContext } from "react-router-dom";
import { type ApiError, api, asApiError } from "../api/client";
import type { Seller } from "../api/types/Seller";
import { Page } from "../components/Page";

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white disabled:opacity-50";
const OUTLINE =
  "w-fit rounded-md border border-neutral-300 px-4 py-2 font-medium text-sm disabled:opacity-50";
const DANGER =
  "w-fit rounded-md bg-red-700 px-4 py-2 font-medium text-sm text-white disabled:opacity-50";
const INPUT = "rounded-md border border-neutral-300 px-3 py-2 text-base";

/** `/settings`: the account. The name changes here, the session ends here,
 * and the account is deleted here, once its email is typed. */
export function AccountSettings() {
  const seller = useOutletContext<Seller>();
  const navigate = useNavigate();
  const [signingOut, setSigningOut] = useState(false);

  // The home asks who is signed in as it mounts, so the session's end is
  // shown by the server's answer there, not assumed here.
  async function signOut() {
    setSigningOut(true);
    await api.post("/api/auth/logout").catch(() => undefined);
    navigate("/", { replace: true });
  }

  return (
    <Page>
      <h1 className="font-semibold text-2xl tracking-tight">Settings</h1>

      <section className="flex flex-col gap-4">
        <h2 className="font-medium text-lg">Account</h2>
        <p className="text-neutral-600 text-sm">
          Signed in as <span className="text-neutral-900">{seller.email}</span>.
        </p>
        <NameForm seller={seller} />
        <button
          type="button"
          onClick={signOut}
          disabled={signingOut}
          className={OUTLINE}
        >
          Sign out
        </button>
      </section>

      <section className="flex flex-col gap-4 border-t border-neutral-200 pt-4">
        <h2 className="font-medium text-lg">Delete account</h2>
        <p className="text-neutral-600 text-sm">
          This removes the account and everything it owns. There is no undo.
        </p>
        <DeleteAccount
          seller={seller}
          onDeleted={() => navigate("/", { replace: true })}
        />
      </section>
    </Page>
  );
}

const NAME_MAX_CHARS = 80;

function NameForm({ seller }: { seller: Seller }) {
  const [name, setName] = useState(seller.name);
  const [savedName, setSavedName] = useState(seller.name);
  const [saved, setSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<ApiError | null>(null);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving || name === savedName) {
      return;
    }
    setSaving(true);
    setFailure(null);
    try {
      const saved = await api.patch<Seller>("/api/me", { name });
      setName(saved.name);
      setSavedName(saved.name);
      setSaved(true);
    } catch (error) {
      setFailure(asApiError(error));
    }
    setSaving(false);
  }

  function edit(next: string) {
    setName(next);
    setSaved(false);
  }

  return (
    <form onSubmit={save} className="flex flex-col gap-2">
      <label htmlFor="name" className="flex flex-col gap-1 text-sm">
        Name
        <input
          id="name"
          maxLength={NAME_MAX_CHARS}
          required
          value={name}
          onChange={(event) => edit(event.target.value)}
          className={INPUT}
        />
      </label>
      {failure !== null && (
        <p role="alert" className="text-red-700 text-sm">
          {failure.message}
        </p>
      )}
      {saved && (
        <p role="status" className="text-neutral-600 text-sm">
          Saved
        </p>
      )}
      <button
        type="submit"
        disabled={saving || name === savedName}
        className={BUTTON}
      >
        Save name
      </button>
    </form>
  );
}

function DeleteAccount({
  seller,
  onDeleted,
}: {
  seller: Seller;
  onDeleted: () => void;
}) {
  const [typed, setTyped] = useState("");
  const [deleting, setDeleting] = useState(false);
  const [failure, setFailure] = useState<ApiError | null>(null);

  // The address is kept trimmed and lowercase, so the typed one is read so.
  const confirmed = typed.trim().toLowerCase() === seller.email;

  async function remove() {
    if (!confirmed || deleting) {
      return;
    }
    setDeleting(true);
    setFailure(null);
    try {
      await api.delete("/api/me");
      onDeleted();
    } catch (error) {
      setFailure(asApiError(error));
      setDeleting(false);
    }
  }

  return (
    <div className="flex flex-col gap-2">
      <label htmlFor="confirm-email" className="flex flex-col gap-1 text-sm">
        Type your email to confirm
        <input
          id="confirm-email"
          type="email"
          autoComplete="off"
          value={typed}
          onChange={(event) => setTyped(event.target.value)}
          className={INPUT}
        />
      </label>
      {failure !== null && (
        <p role="alert" className="text-red-700 text-sm">
          {failure.message}
        </p>
      )}
      <button
        type="button"
        onClick={remove}
        disabled={!confirmed || deleting}
        className={DANGER}
      >
        Delete account
      </button>
    </div>
  );
}
