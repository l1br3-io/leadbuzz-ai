import { Link } from "react-router-dom";
import { api } from "../api/client";
import type { Seller } from "../api/types/Seller";
import { Page } from "../components/Page";
import { useSeller } from "../identity/useSeller";

/** `/`: what the app is called, and, by who is signed in, the way in or
 * the way around an account. */
export function HomeView() {
  const { who, refresh } = useSeller();

  return (
    <Page>
      <h1 className="font-semibold text-3xl tracking-tight">leadbuzz</h1>
      {who.status === "seller" ? (
        <Account seller={who.seller} onSignedOut={refresh} />
      ) : (
        <>
          <p className="text-neutral-600 text-sm">Sign in to continue.</p>
          <Link
            to="/sign-in"
            className="w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white"
          >
            Sign in
          </Link>
        </>
      )}
    </Page>
  );
}

function Account({
  seller,
  onSignedOut,
}: {
  seller: Seller;
  onSignedOut: () => void;
}) {
  async function signOut() {
    // Whether the server ended the session or not, `/api/me` is asked again,
    // and the home is what that answer says.
    await api.post("/api/auth/logout").catch(() => undefined);
    onSignedOut();
  }

  return (
    <>
      <p className="text-sm">
        Signed in as <span className="font-medium">{seller.name}</span> (
        {seller.email})
      </p>
      <Link
        to="/settings"
        className="w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white"
      >
        Settings
      </Link>
      <button
        type="button"
        onClick={signOut}
        className="w-fit rounded-md border border-neutral-300 px-4 py-2 font-medium text-sm"
      >
        Sign out
      </button>
    </>
  );
}
