import { useState, type ReactNode } from "react";
import { Link, useLocation } from "react-router-dom";
import { api } from "../api/client";
import type { Seller } from "../api/types/Seller";
import { Page } from "../components/Page";

const LINK =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white";
const OUTLINE =
  "w-fit rounded-md border border-neutral-300 px-4 py-2 font-medium text-sm disabled:opacity-50";

/** The app's name, as the home page's title. */
export function AppTitle() {
  return <h1 className="font-semibold text-3xl tracking-tight">leadbuzz</h1>;
}

/** The frame of every page a seller sees: the app's name, who is signed in,
 * the way to their settings, and the way out; then the page. On the home
 * page the name is the page's title; from any other page it is the way back.
 *
 * `onSignedOut` shows the session's end once the server has been asked to
 * end it, without assuming it did: the home asks `/api/me` again, and shows
 * what that answer says. */
export function SignedInLayout({
  seller,
  onSignedOut,
  children,
}: {
  seller: Seller;
  onSignedOut: () => void;
  children: ReactNode;
}) {
  const home = useLocation().pathname === "/";
  const [signingOut, setSigningOut] = useState(false);

  async function signOut() {
    setSigningOut(true);
    await api.post("/api/auth/logout").catch(() => undefined);
    onSignedOut();
  }

  return (
    <Page>
      <header className="flex flex-col gap-2 border-b border-neutral-200 pb-4">
        {home ? (
          <AppTitle />
        ) : (
          <Link to="/" className="w-fit font-semibold text-xl tracking-tight">
            leadbuzz
          </Link>
        )}
        <p className="text-sm">
          Signed in as <span className="font-medium">{seller.name}</span> (
          <span>{seller.email}</span>)
        </p>
        <nav aria-label="Account" className="flex gap-4">
          <Link to="/settings" className={LINK}>
            Settings
          </Link>
          <button
            type="button"
            onClick={signOut}
            disabled={signingOut}
            className={OUTLINE}
          >
            Sign out
          </button>
        </nav>
      </header>
      {children}
    </Page>
  );
}
