import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import type { Note } from "../api/types/Note";
import type { TimelineItem } from "../api/types/TimelineItem";
import { Timeline } from "./Timeline";

const NOW = new Date("2026-12-21T12:00:00Z");

const NOTE: Note = {
  id: "0a1b2c3d-4e5f-4a6b-8c7d-0e1f2a3b4c5d",
  at: "2026-12-21T11:30:00Z",
  author: "seller",
  body: "Called, no answer.",
  updated_at: "2026-12-21T11:30:00Z",
};

const AGAIN: Note = {
  id: "1b2c3d4e-5f6a-4b7c-8d9e-0f1a2b3c4d5e",
  at: "2026-12-21T11:45:00Z",
  author: "system",
  body: "Is it still available?",
  updated_at: "2026-12-21T11:45:00Z",
};

/** A card's timeline as the API sends it: the arrival, a change of the
 * status, the seller's note, and the app's. */
const TIMELINE: TimelineItem[] = [
  {
    kind: "arrived",
    at: "2026-12-21T10:00:00Z",
    source: "meta_lead_ad",
    campaign: "Spring sale",
  },
  { kind: "status", at: "2026-12-21T11:00:00Z", from: "new", to: "contacted" },
  { kind: "note", ...NOTE },
  { kind: "note", ...AGAIN },
];

type Save = (note: Note, body: string) => Promise<void>;
type Remove = (note: Note) => Promise<void>;

function show(onSave: Save = async () => undefined, onDelete?: Remove) {
  render(
    <Timeline
      items={TIMELINE}
      onSave={onSave}
      onDelete={onDelete ?? (async () => undefined)}
    />,
  );
}

/** The entry at `index`, top to bottom. */
function entry(index: number): HTMLElement {
  const found = screen.getAllByRole("listitem")[index];
  if (found === undefined) {
    throw new Error(`no entry at ${index}`);
  }
  return found;
}

/** What is typed in the entry's form. */
function typed(inEntry: HTMLElement): string {
  return (within(inEntry).getByLabelText("Note") as HTMLTextAreaElement).value;
}

function startRewrite() {
  fireEvent.click(within(entry(2)).getByRole("button", { name: "Edit" }));
}

/** An ask the test holds back, to give once the entry has moved on. */
function held(): { promise: Promise<void>; release: () => void } {
  let release: () => void = () => undefined;
  const promise = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { promise, release };
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("Timeline", () => {
  it("is in time order, the arrival first, then the change and the notes", () => {
    show();

    expect(
      within(entry(0)).getByText("Arrived from Meta lead ad"),
    ).toBeTruthy();
    expect(
      within(entry(1)).getByText("Moved from New to Contacted"),
    ).toBeTruthy();
    expect(within(entry(2)).getByText("Called, no answer.")).toBeTruthy();
    expect(within(entry(3)).getByText("Is it still available?")).toBeTruthy();
    expect(screen.getAllByRole("listitem")).toHaveLength(4);
  });

  it("tags the arrival with its campaign, and says when each entry happened", () => {
    show();

    expect(within(entry(0)).getByText("Spring sale")).toBeTruthy();
    expect(within(entry(0)).getByText("2 h ago")).toBeTruthy();
    expect(within(entry(1)).getByText("1 h ago")).toBeTruthy();
    expect(within(entry(2)).getByText("30 min ago")).toBeTruthy();
    expect(within(entry(3)).getByText("15 min ago")).toBeTruthy();
  });

  it("marks the app's note as what the person sent again", () => {
    show();

    expect(within(entry(3)).getByText("Sent again")).toBeTruthy();
    expect(within(entry(2)).queryByText("Sent again")).toBeNull();
  });

  it("lets the seller rewrite and delete their own note, and not the app's", () => {
    show();

    expect(within(entry(2)).getByRole("button", { name: "Edit" })).toBeTruthy();
    expect(
      within(entry(2)).getByRole("button", { name: "Delete" }),
    ).toBeTruthy();
    expect(within(entry(3)).queryByRole("button")).toBeNull();
  });
});

describe("rewriting a note", () => {
  it("turns the note into its form on Edit, and back on Cancel", () => {
    show();
    startRewrite();

    expect(typed(entry(2))).toBe("Called, no answer.");
    expect(
      within(entry(2)).queryByRole("button", { name: "Delete" }),
    ).toBeNull();

    fireEvent.click(within(entry(2)).getByRole("button", { name: "Cancel" }));

    expect(within(entry(2)).getByText("Called, no answer.")).toBeTruthy();
    expect(within(entry(2)).queryByLabelText("Note")).toBeNull();
  });

  it("sends the body trimmed, and leaves the edit once it is saved", async () => {
    const onSave = vi.fn(async (_note: Note, _body: string) => undefined);
    show(onSave);
    startRewrite();
    fireEvent.change(within(entry(2)).getByLabelText("Note"), {
      target: { value: "  Called twice, no answer.  " },
    });
    fireEvent.click(within(entry(2)).getByRole("button", { name: "Save" }));

    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ id: NOTE.id }),
      "Called twice, no answer.",
    );
    await waitFor(() =>
      expect(within(entry(2)).queryByLabelText("Note")).toBeNull(),
    );
  });

  it("keeps the edit, and says why, when the server would not save it", async () => {
    show(async () => {
      throw new ApiError(
        403,
        "forbidden",
        "a system note stays as it was written",
      );
    });
    startRewrite();
    fireEvent.change(within(entry(2)).getByLabelText("Note"), {
      target: { value: "Called twice, no answer." },
    });
    fireEvent.click(within(entry(2)).getByRole("button", { name: "Save" }));

    expect((await within(entry(2)).findByRole("alert")).textContent).toBe(
      "a system note stays as it was written",
    );
    expect(typed(entry(2))).toBe("Called twice, no answer.");
  });
});

describe("deleting a note", () => {
  it("asks once for the note to go, while the first ask is on its way", async () => {
    const first = held();
    const onDelete = vi.fn((_note: Note) => first.promise);
    show(undefined, onDelete);
    fireEvent.click(within(entry(2)).getByRole("button", { name: "Delete" }));
    expect(
      (
        within(entry(2)).getByRole("button", {
          name: "Delete",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    fireEvent.click(within(entry(2)).getByRole("button", { name: "Delete" }));

    expect(onDelete).toHaveBeenCalledTimes(1);
    expect(onDelete).toHaveBeenCalledWith(
      expect.objectContaining({ id: NOTE.id }),
    );
    await act(async () => {
      first.release();
    });
  });

  it("keeps the note, and says why, when the server would not delete it", async () => {
    show(undefined, async () => {
      throw new ApiError(404, "not_found", "not found");
    });

    fireEvent.click(within(entry(2)).getByRole("button", { name: "Delete" }));

    expect((await within(entry(2)).findByRole("alert")).textContent).toBe(
      "not found",
    );
    expect(within(entry(2)).getByText("Called, no answer.")).toBeTruthy();
    expect(
      (
        within(entry(2)).getByRole("button", {
          name: "Delete",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(false);
  });
});
