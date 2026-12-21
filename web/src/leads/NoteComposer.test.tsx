import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { NoteComposer } from "./NoteComposer";

const BAD_BODY = "a note has 1 to 2000 characters";

type Words = {
  initial?: string;
  submitLabel?: string;
  onCancel?: () => void;
  onSubmit?: (body: string) => Promise<void>;
};

/** The form, asking `onSubmit` as its button is pressed. */
function show(words: Words = {}) {
  const send = vi.fn(words.onSubmit ?? (async () => undefined));
  render(
    <NoteComposer
      initial={words.initial}
      submitLabel={words.submitLabel ?? "Add note"}
      onCancel={words.onCancel}
      onSubmit={send}
    />,
  );
  return send;
}

function written(): string {
  return (screen.getByLabelText("Note") as HTMLTextAreaElement).value;
}

function write(body: string) {
  fireEvent.change(screen.getByLabelText("Note"), {
    target: { value: body },
  });
}

/** An ask the test holds back, to give once the form has moved on. */
function held(): { promise: Promise<void>; release: () => void } {
  let release: () => void = () => undefined;
  const promise = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { promise, release };
}

afterEach(() => {
  cleanup();
});

describe("a new note", () => {
  it("has nothing to send until something is written, and no way out", () => {
    show();

    expect(written()).toBe("");
    expect(
      (screen.getByRole("button", { name: "Add note" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    // Cancel is the way out of a rewrite, and a new note is not one.
    expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
    write("   ");
    expect(
      (screen.getByRole("button", { name: "Add note" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("is sent trimmed, and the form is empty for the next one", async () => {
    const send = show();
    write("  Called, no answer.  ");

    fireEvent.click(screen.getByRole("button", { name: "Add note" }));

    expect(send.mock.calls).toEqual([["Called, no answer."]]);
    await waitFor(() => expect(written()).toBe(""));
    expect(
      (screen.getByRole("button", { name: "Add note" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("is sent once, while the first is on its way", async () => {
    const first = held();
    const send = show({ onSubmit: () => first.promise });
    write("Hello");
    fireEvent.click(screen.getByRole("button", { name: "Add note" }));
    expect(
      (screen.getByRole("button", { name: "Add note" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Add note" }));

    expect(send).toHaveBeenCalledTimes(1);
    await act(async () => {
      first.release();
    });
  });

  it("stays as typed, with the server's reason, when the note was not taken", async () => {
    show({
      onSubmit: async () => {
        throw new ApiError(422, "validation_error", BAD_BODY);
      },
    });
    write("Hello");
    fireEvent.click(screen.getByRole("button", { name: "Add note" }));

    expect((await screen.findByRole("alert")).textContent).toBe(BAD_BODY);
    expect(written()).toBe("Hello");
    expect(
      (screen.getByRole("button", { name: "Add note" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
  });
});

describe("a note being rewritten", () => {
  it("starts from the note's body, and Cancel leaves the rewrite", () => {
    const onCancel = vi.fn();
    show({
      initial: "Called, no answer.",
      submitLabel: "Save",
      onCancel,
    });

    expect(written()).toBe("Called, no answer.");
    expect(
      (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it("sends the body as rewritten, trimmed", async () => {
    const send = show({ initial: "Called, no answer.", submitLabel: "Save" });
    write("  Called twice, no answer.  ");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(send.mock.calls).toEqual([["Called twice, no answer."]]);
  });
});
