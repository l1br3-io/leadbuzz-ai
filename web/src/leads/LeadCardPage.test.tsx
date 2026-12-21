import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LeadCard } from "../api/types/LeadCard";
import type { Note } from "../api/types/Note";
import { LeadCardPage } from "./LeadCardPage";

const NOW = new Date("2026-12-21T12:00:00Z");

const NOTE_ID = "0a1b2c3d-4e5f-4a6b-8c7d-0e1f2a3b4c5d";
const ADDED_ID = "2c3d4e5f-6a7b-4c8d-9e0f-1a2b3c4d5e6f";

const NOTE: Note = {
  id: NOTE_ID,
  at: "2026-12-21T10:10:00Z",
  author: "seller",
  body: "Called, no answer.",
  updated_at: "2026-12-21T10:10:00Z",
};

const CARD: LeadCard = {
  id: "9b2c7f4a-3c4d-4e5f-8a9b-1d2e3f4a5b6c",
  name: "Ada Lovelace",
  phone: "+6591234567",
  source: "meta_lead_ad",
  campaign: "Spring sale",
  status: "contacted",
  created_at: "2026-12-21T10:00:00Z",
  message: "Hi, I'm interested in the two-bedroom unit.",
  updated_at: "2026-12-21T10:05:00Z",
  timeline: [
    {
      kind: "arrived",
      at: "2026-12-21T10:00:00Z",
      source: "meta_lead_ad",
      campaign: "Spring sale",
    },
    {
      kind: "status",
      at: "2026-12-21T10:05:00Z",
      from: "new",
      to: "contacted",
    },
    { kind: "note", ...NOTE },
    {
      kind: "note",
      id: "1b2c3d4e-5f6a-4b7c-8d9e-0f1a2b3c4d5e",
      at: "2026-12-21T10:15:00Z",
      author: "system",
      body: "Is it still available?",
      updated_at: "2026-12-21T10:15:00Z",
    },
  ],
};

const PATH = `/api/leads/${CARD.id}`;
const NOTES = `${PATH}/notes`;

const CARD_OPEN = "this person already has an open card";

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function noContent(): Response {
  return new Response(null, { status: 204 });
}

type Answer = () => Response | Promise<Response>;

/** The API with one answer per call, as `METHOD /path` says it, and one
 * per path for the rest; a call it has none for answers 404. */
function stubApi(answers: Record<string, Answer>) {
  const fetchMock = vi.fn((path: string, init?: RequestInit) => {
    const byCall = answers[`${init?.method ?? "GET"} ${String(path)}`];
    const byPath = answers[String(path)];
    return Promise.resolve((byCall ?? byPath ?? (() => json(404, {})))());
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

/** The calls made to `METHOD /path`, each with its body parsed. */
function callsTo(fetchMock: ReturnType<typeof vi.fn>, call: string) {
  return fetchMock.mock.calls
    .map(([path, init]) => ({
      call: `${init?.method ?? "GET"} ${String(path)}`,
      body: JSON.parse(String(init?.body ?? "null")) as unknown,
    }))
    .filter((made) => made.call === call);
}

/** Every path the card asked for. */
function asked(fetchMock: ReturnType<typeof vi.fn>): string[] {
  return fetchMock.mock.calls.map(([path]) => String(path));
}

/** The card, on a page of its own at the lead's address, asking the API as
 * `answers` says. */
function show(answers: Record<string, Answer>) {
  const fetchMock = stubApi(answers);
  render(
    <MemoryRouter initialEntries={[`/leads/${CARD.id}`]}>
      <Routes>
        <Route path="/leads/:id" element={<LeadCardPage />} />
      </Routes>
    </MemoryRouter>,
  );
  return fetchMock;
}

/** Waits until the lead is on screen. */
async function shown() {
  await screen.findByRole("heading", { level: 1, name: "Ada Lovelace" });
}

/** The timeline's entry at `index`, top to bottom. */
function entry(index: number): HTMLElement {
  const found = screen.getAllByRole("listitem")[index];
  if (found === undefined) {
    throw new Error(`no entry at ${index}`);
  }
  return found;
}

/** Whether the chip reads as the one pressed. */
function pressed(name: string): string | null {
  return screen.getByRole("button", { name }).getAttribute("aria-pressed");
}

/** An answer the test holds back, to give once the page has moved on. */
function held(): {
  response: Promise<Response>;
  release: (answer: Response) => void;
} {
  let release: (answer: Response) => void = () => undefined;
  const response = new Promise<Response>((resolve) => {
    release = resolve;
  });
  return { response, release };
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("the card", () => {
  it("shows the lead: who, how to reach them, what they wrote, where they came from, and where they are", async () => {
    show({ [PATH]: () => json(200, CARD) });

    await shown();
    expect(screen.getByText("+6591234567")).toBeTruthy();
    expect(
      screen.getByText("Hi, I'm interested in the two-bedroom unit."),
    ).toBeTruthy();
    expect(screen.getByText("Meta lead ad")).toBeTruthy();
    // Once on the card, and once where the timeline says the lead arrived.
    expect(screen.getAllByText("Spring sale")).toHaveLength(2);
    expect(pressed("Contacted")).toBe("true");
    expect(pressed("New")).toBe("false");
  });

  it("says there is no message when the person wrote none", async () => {
    show({ [PATH]: () => json(200, { ...CARD, message: "" }) });

    await shown();
    expect(screen.getByText("No message.")).toBeTruthy();
  });

  it("asks for the card once, by the lead's address, and not for the list", async () => {
    const fetchMock = show({ [PATH]: () => json(200, CARD) });

    await shown();
    expect(asked(fetchMock)).toEqual([PATH]);
  });

  it("says it is loading until the card comes", async () => {
    const first = held();
    show({ [PATH]: () => first.response });

    expect(screen.getByRole("status").textContent).toBe("Loading…");

    first.release(json(200, CARD));
    await shown();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("says the lead is not there, for an address that is nobody's", async () => {
    show({
      [PATH]: () =>
        json(404, { error: { code: "not_found", message: "not found" } }),
    });

    expect(
      await screen.findByRole("heading", { level: 1, name: "Lead not found" }),
    ).toBeTruthy();
    expect(screen.queryAllByRole("button", { name: "Contacted" })).toHaveLength(
      0,
    );
  });

  it("says when the card could not load, and asks again", async () => {
    let attempts = 0;
    const fetchMock = show({
      [PATH]: () => {
        attempts += 1;
        return attempts === 1
          ? json(503, {
              error: { code: "unavailable", message: "service unavailable" },
            })
          : json(200, CARD);
      },
    });

    expect((await screen.findByRole("alert")).textContent).toBe(
      "Could not load the lead.",
    );

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    await shown();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(asked(fetchMock)).toEqual([PATH, PATH]);
  });
});

describe("the status", () => {
  it("picking a status sends the change, and the timeline gains the event", async () => {
    const fetchMock = show({
      [PATH]: () => json(200, CARD),
      [`PATCH ${PATH}`]: () => noContent(),
    });
    await shown();

    fireEvent.click(screen.getByRole("button", { name: "Qualified" }));

    await waitFor(() => expect(pressed("Qualified")).toBe("true"));
    expect(callsTo(fetchMock, `PATCH ${PATH}`)).toEqual([
      { call: `PATCH ${PATH}`, body: { status: "qualified" } },
    ]);
    // The event is the timeline's last entry, from the status the lead had.
    expect(screen.getAllByRole("listitem")).toHaveLength(5);
    expect(
      within(entry(4)).getByText("Moved from Contacted to Qualified"),
    ).toBeTruthy();
    expect(entry(4).querySelector("time")?.getAttribute("datetime")).toBe(
      NOW.toISOString(),
    );
  });

  it("does not send the status the lead already has", async () => {
    const fetchMock = show({
      [PATH]: () => json(200, CARD),
      [`PATCH ${PATH}`]: () => noContent(),
    });
    await shown();

    fireEvent.click(screen.getByRole("button", { name: "Contacted" }));

    expect(callsTo(fetchMock, `PATCH ${PATH}`)).toHaveLength(0);
    expect(screen.getAllByRole("listitem")).toHaveLength(4);
  });

  it("sends one change at a time", async () => {
    const first = held();
    const fetchMock = show({
      [PATH]: () => json(200, CARD),
      [`PATCH ${PATH}`]: () => first.response,
    });
    await shown();

    fireEvent.click(screen.getByRole("button", { name: "Qualified" }));
    expect(
      (screen.getByRole("button", { name: "Won" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Won" }));

    // The card was read once, and the change is on its way once.
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(callsTo(fetchMock, `PATCH ${PATH}`)).toHaveLength(1);
    first.release(noContent());
    await waitFor(() => expect(pressed("Qualified")).toBe("true"));
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: "Won" }) as HTMLButtonElement)
          .disabled,
      ).toBe(false),
    );
  });

  it("keeps the status, and says why, when the server would not change it", async () => {
    show({
      [PATH]: () => json(200, CARD),
      [`PATCH ${PATH}`]: () =>
        json(422, { error: { code: "validation_error", message: CARD_OPEN } }),
    });
    await shown();

    fireEvent.click(screen.getByRole("button", { name: "Qualified" }));

    expect((await screen.findByRole("alert")).textContent).toBe(CARD_OPEN);
    expect(pressed("Contacted")).toBe("true");
    expect(pressed("Qualified")).toBe("false");
    expect(screen.getAllByRole("listitem")).toHaveLength(4);
    expect(
      (screen.getByRole("button", { name: "Qualified" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
  });
});

describe("notes", () => {
  it("a new note is sent, and the timeline gains it", async () => {
    const added: Note = {
      id: ADDED_ID,
      at: NOW.toISOString(),
      author: "seller",
      body: "Called back, left a voicemail.",
      updated_at: NOW.toISOString(),
    };
    const fetchMock = show({
      [PATH]: () => json(200, CARD),
      [`POST ${NOTES}`]: () => json(201, added),
    });
    await shown();

    fireEvent.change(screen.getByLabelText("Note"), {
      target: { value: "  Called back, left a voicemail.  " },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add note" }));

    // The note is the timeline's last entry, after the app's own.
    await waitFor(() =>
      expect(screen.getAllByRole("listitem")).toHaveLength(5),
    );
    expect(
      within(entry(4)).getByText("Called back, left a voicemail."),
    ).toBeTruthy();
    expect(callsTo(fetchMock, `POST ${NOTES}`)).toEqual([
      {
        call: `POST ${NOTES}`,
        body: { body: "Called back, left a voicemail." },
      },
    ]);
    await waitFor(() =>
      expect((screen.getByLabelText("Note") as HTMLTextAreaElement).value).toBe(
        "",
      ),
    );
  });

  it("a note is rewritten, and its entry says what it says now", async () => {
    const fetchMock = show({
      [PATH]: () => json(200, CARD),
      [`PATCH ${NOTES}/${NOTE_ID}`]: () =>
        json(200, { ...NOTE, body: "Called twice, no answer." }),
    });
    await shown();

    fireEvent.click(within(entry(2)).getByRole("button", { name: "Edit" }));
    fireEvent.change(within(entry(2)).getByLabelText("Note"), {
      target: { value: "Called twice, no answer." },
    });
    fireEvent.click(within(entry(2)).getByRole("button", { name: "Save" }));

    expect(
      await within(entry(2)).findByText("Called twice, no answer."),
    ).toBeTruthy();
    await waitFor(() =>
      expect(within(entry(2)).queryByLabelText("Note")).toBeNull(),
    );
    expect(callsTo(fetchMock, `PATCH ${NOTES}/${NOTE_ID}`)).toEqual([
      {
        call: `PATCH ${NOTES}/${NOTE_ID}`,
        body: { body: "Called twice, no answer." },
      },
    ]);
  });

  it("a note is deleted, and the timeline loses it", async () => {
    const fetchMock = show({
      [PATH]: () => json(200, CARD),
      [`DELETE ${NOTES}/${NOTE_ID}`]: () => noContent(),
    });
    await shown();

    fireEvent.click(within(entry(2)).getByRole("button", { name: "Delete" }));

    await waitFor(() =>
      expect(screen.getAllByRole("listitem")).toHaveLength(3),
    );
    expect(screen.queryByText("Called, no answer.")).toBeNull();
    expect(screen.getByText("Is it still available?")).toBeTruthy();
    expect(callsTo(fetchMock, `DELETE ${NOTES}/${NOTE_ID}`)).toHaveLength(1);
  });
});
