import { createBrowserRouter, Link } from "react-router-dom";
import { Page } from "../components/Page";
import { SignInPage } from "../identity/SignInPage";
import { HomeView } from "./Home";
import { RequireSeller } from "./RequireSeller";

export function NotFoundView() {
  return (
    <Page>
      <h1 className="font-semibold text-2xl tracking-tight">Page not found</h1>
      <p className="text-neutral-600 text-sm">No route matches this address.</p>
      <Link
        to="/"
        className="w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white"
      >
        Back to home
      </Link>
    </Page>
  );
}

/** `/settings`: the account page's frame. Its sections arrive with the
 * modules that own them. */
export function SettingsView() {
  return (
    <Page>
      <h1 className="font-semibold text-2xl tracking-tight">Settings</h1>
      <p className="text-neutral-600 text-sm">
        The account is managed from here.
      </p>
    </Page>
  );
}

/** `/` and `/sign-in` are anyone's; every other page hangs from
 * `RequireSeller`. */
export function createAppRouter() {
  return createBrowserRouter([
    {
      path: "/",
      element: <HomeView />,
    },
    {
      path: "/sign-in",
      element: <SignInPage />,
    },
    {
      path: "/settings",
      element: <RequireSeller />,
      children: [{ index: true, element: <SettingsView /> }],
    },
    {
      path: "*",
      element: <NotFoundView />,
    },
  ]);
}
