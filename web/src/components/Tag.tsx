import type { ReactNode } from "react";

/** One short label on a thing, as a lead's source or campaign: a pill of
 * text, read in the line it sits in. */
export function Tag({ children }: { children: ReactNode }) {
  return (
    <span className="inline-flex w-fit items-center rounded-full border border-neutral-300 px-2 py-0.5 text-xs text-neutral-700">
      {children}
    </span>
  );
}
