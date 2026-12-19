import { createBrowserRouter, Link } from "react-router-dom";

export function HomeView() {
  return (
    <main className="mx-auto flex min-h-screen max-w-md flex-col justify-center gap-4 px-6 py-12">
      <h1 className="font-semibold text-3xl tracking-tight">leadbuzz</h1>
      <p className="text-neutral-600 text-sm">
        Service shell is running. Sign-in and lead inbox arrive in later
        modules.
      </p>
    </main>
  );
}

export function NotFoundView() {
  return (
    <main className="mx-auto flex min-h-screen max-w-md flex-col justify-center gap-4 px-6 py-12">
      <h1 className="font-semibold text-2xl tracking-tight">Page not found</h1>
      <p className="text-neutral-600 text-sm">No route matches this address.</p>
      <Link
        to="/"
        className="w-fit rounded-md bg-neutral-900 px-4 py-2 font-medium text-sm text-white"
      >
        Back to home
      </Link>
    </main>
  );
}

export function createAppRouter() {
  return createBrowserRouter([
    {
      path: "/",
      element: <HomeView />,
    },
    {
      path: "*",
      element: <NotFoundView />,
    },
  ]);
}
