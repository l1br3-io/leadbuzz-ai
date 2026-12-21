import type { ReactNode } from "react";

/** The place a list has when it has nothing: in a heading, what is empty,
 * and under it a line on what that means or what to do about it. */
export function EmptyState({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  return (
    <div className="flex flex-col gap-1 rounded-md border border-dashed border-neutral-300 px-4 py-8 text-center">
      <h2 className="font-medium text-lg">{title}</h2>
      <p className="text-neutral-600 text-sm">{children}</p>
    </div>
  );
}
