import { Link } from "react-router-dom";
import { Page } from "../components/Page";
import { useSeller } from "../identity/useSeller";
import { InboxPage } from "../leads/InboxPage";
import { AppTitle, SignedInLayout } from "./SignedInLayout";

const BUTTON =
  "w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white";

/** `/`: the inbox for a seller; for anyone else, what the app is called and
 * the way in. A reading of who is signed in that fails is not a guest's: the
 * page waits for one that answers. */
export function HomeView() {
  const { who, refresh } = useSeller();

  if (who.status === "seller") {
    return (
      <SignedInLayout seller={who.seller} onSignedOut={refresh}>
        <InboxPage />
      </SignedInLayout>
    );
  }

  return (
    <Page>
      <AppTitle />
      {who.status === "failed" && (
        <>
          <p role="alert" className="text-neutral-600 text-sm">
            Could not check who is signed in.
          </p>
          <button type="button" onClick={refresh} className={BUTTON}>
            Try again
          </button>
        </>
      )}
      {who.status === "guest" && (
        <>
          <p className="text-neutral-600 text-sm">Sign in to continue.</p>
          <Link to="/sign-in" className={BUTTON}>
            Sign in
          </Link>
        </>
      )}
    </Page>
  );
}
