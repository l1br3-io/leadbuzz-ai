import { Navigate, Outlet, useLocation, useNavigate } from "react-router-dom";
import { Page } from "../components/Page";
import { useSeller } from "../identity/useSeller";
import { SignedInLayout } from "./SignedInLayout";

/** The gate of every page that needs a session but the home's. A seller
 * sees the page, in the frame every page of theirs shares; a guest is sent
 * to the sign-in page with the way back in the address. */
export function RequireSeller() {
  const { who, refresh } = useSeller();
  const location = useLocation();
  const navigate = useNavigate();

  // The seller read at the gate is the page's to show, so no page asks again.
  if (who.status === "seller") {
    return (
      // The home asks who is signed in as it mounts, so the session's end is
      // shown by the server's answer there, not assumed here.
      <SignedInLayout
        seller={who.seller}
        onSignedOut={() => navigate("/", { replace: true })}
      >
        <Outlet context={who.seller} />
      </SignedInLayout>
    );
  }

  // A failed reading is not a guest: a server that cannot be reached would
  // send every seller to the sign-in page otherwise. The page waits instead.
  if (who.status === "failed") {
    return (
      <Page>
        <p role="alert" className="text-neutral-600 text-sm">
          Could not check who is signed in.
        </p>
        <button
          type="button"
          onClick={refresh}
          className="w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white"
        >
          Try again
        </button>
      </Page>
    );
  }

  if (who.status === "checking") {
    return (
      <Page>
        <p className="text-neutral-600 text-sm">Checking who is signed in…</p>
      </Page>
    );
  }

  const back = location.pathname + location.search;
  return <Navigate to={`/sign-in?next=${encodeURIComponent(back)}`} replace />;
}
