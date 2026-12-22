import { createBrowserRouter, Link } from "react-router-dom";
import { Page } from "../components/Page";
import { AccountSettings } from "../identity/AccountSettings";
import { SignInPage } from "../identity/SignInPage";
import { LeadCardPage } from "../leads/LeadCardPage";
import { HomeView } from "./Home";
import { RequireSeller } from "./RequireSeller";
import { FormSettingsPage } from "../web-forms/FormSettingsPage";
import { PublicFormPage } from "../web-forms/PublicFormPage";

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

/** `/`, `/sign-in`, and `/f/:slug` are anyone's; every other page hangs from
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
      path: "/f/:slug",
      element: <PublicFormPage />,
    },
    {
      path: "/settings",
      element: <RequireSeller />,
      children: [
        { index: true, element: <AccountSettings /> },
        { path: "form", element: <FormSettingsPage /> },
      ],
    },
    {
      path: "/leads/:id",
      element: <RequireSeller />,
      children: [{ index: true, element: <LeadCardPage /> }],
    },
    {
      path: "*",
      element: <NotFoundView />,
    },
  ]);
}
