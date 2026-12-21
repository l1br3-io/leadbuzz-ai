import type { ReactNode } from "react";

/** A page's frame: one narrow column, centred, the same on every page. */
export function Page({ children }: { children: ReactNode }) {
  return (
    <main className="mx-auto flex min-h-screen max-w-md flex-col justify-center gap-4 px-6 py-12">
      {children}
    </main>
  );
}
