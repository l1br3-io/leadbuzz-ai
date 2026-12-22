import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { LeadCounts } from "../api/types/LeadCounts";
import type { LeadItem } from "../api/types/LeadItem";
import type { LeadPage } from "../api/types/LeadPage";
import { InboxPage } from "./InboxPage";

const COUNTS: LeadCounts = {
  new: 3,
  contacted: 1,
  qualified: 0,
  won: 0,
  lost: 0,
};

/** A lead, as `Lead <id>`, new and from the web form unless said otherwise. */
function lead(id: string, over: Partial<LeadItem> = {}): LeadItem {
  return {
    id: `00000000-0000-4000-8000-${id.padStart(12, "0")}`,
    name: `Lead ${id}`,
    phone: "+6591234567",
    source: "web_form",
    campaign: null,
    status: "new",
    created_at: "2026-12-21T00:00:00Z",
    ...over,
  };
}

function page(leads: LeadItem[], nextCursor: string | null = null): LeadPage {
  return { leads, next_cursor: nextCursor, counts: COUNTS };
}

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function ok(body: unknown): Response {
  return json(200, body);
}

function unavailable(): Response {
  return json(503, {
    error: { code: "unavailable", message: "service unavailable" },
  });
}

type Answer = () => Response | Promise<Response>;

/** The API, with one answer per path; a path it has none for answers 404. */
function stubApi(answers: Record<string, Answer>) {
  const fetchMock = vi.fn((path: string) =>
    Promise.resolve((answers[String(path)] ?? (() => json(404, {})))()),
  );
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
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

/** The inbox, on a page of its own, asking the API as `answers` says. */
function show(answers: Record<string, Answer>) {
  const fetchMock = stubApi(answers);
  render(
    <MemoryRouter>
      <InboxPage />
    </MemoryRouter>,
  );
  return fetchMock;
}

/** Every path the inbox asked for, in order. */
function asked(fetchMock: ReturnType<typeof vi.fn>): string[] {
  return fetchMock.mock.calls.map(([path]) => String(path));
}

/** The leads on screen by name, top to bottom. A card's name is its first
 * word in its own element. */
function leadsOnScreen(): Array<string | undefined> {
  return screen.getAllByRole("listitem").map((card) => {
    const name = within(card).getByRole("link").querySelector("span");
    return name?.textContent;
  });
}

/** Waits until the client has taken an answer it was given, and for what it did with it. */
async function taken(answer: Response) {
  await waitFor(() => expect(answer.bodyUsed).toBe(true));
  await act(async () => {
    await Promise.resolve();
  });
}

/** The page's visibility, as the browser would report it. jsdom's is its
 * own, so the test sets it by hand; `afterEach` takes that away. */
function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    get: () => state,
  });
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, "visibilityState");
});

describe("the inbox", () => {
  it("asks for the first page once, and lists its leads as they came, the newest first", async () => {
    const fetchMock = show({
      "/api/leads": () => ok(page([lead("b"), lead("a")])),
    });

    expect(await screen.findByRole("link", { name: /^Lead a/ })).toBeTruthy();
    expect(leadsOnScreen()).toEqual(["Lead b", "Lead a"]);
    expect(asked(fetchMock)).toEqual(["/api/leads"]);
  });

  it("says it is loading until the first page comes", async () => {
    const first = held();
    show({ "/api/leads": () => first.response });

    expect(screen.getByRole("status").textContent).toBe("Loading…");

    first.release(ok(page([lead("a")])));
    expect(await screen.findByRole("link", { name: /^Lead a/ })).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("says there are no leads yet when the inbox is empty, and offers the lead form", async () => {
    show({ "/api/leads": () => ok(page([])) });

    expect(
      await screen.findByRole("heading", { name: "No leads yet" }),
    ).toBeTruthy();
    const offer = screen.getByText(/Leads are listed here as they come in\./);
    expect(offer.textContent).toBe(
      "Leads are listed here as they come in. Share your lead form to get your first.",
    );
    expect(
      within(offer)
        .getByRole("link", { name: "Share your lead form" })
        .getAttribute("href"),
    ).toBe("/settings/form");
    expect(screen.queryAllByRole("listitem")).toHaveLength(0);
  });

  it("asks for its list again when the page becomes visible", async () => {
    const fetchMock = show({ "/api/leads": () => ok(page([lead("a")])) });
    await screen.findByRole("link", { name: /^Lead a/ });

    // Hidden, nothing is asked: nobody is looking at the page.
    setVisibility("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(asked(fetchMock)).toEqual(["/api/leads"]);

    setVisibility("visible");
    document.dispatchEvent(new Event("visibilitychange"));

    await waitFor(() =>
      expect(asked(fetchMock)).toEqual(["/api/leads", "/api/leads"]),
    );
    expect(await screen.findByRole("link", { name: /^Lead a/ })).toBeTruthy();
  });

  it("asks for the status of the chip tapped, and every chip keeps its count", async () => {
    const fetchMock = show({
      "/api/leads": () => ok(page([lead("a")])),
      "/api/leads?status=won": () =>
        ok(page([lead("w", { name: "Won One", status: "won" })])),
    });
    await screen.findByRole("link", { name: /^Lead a/ });

    fireEvent.click(screen.getByRole("button", { name: "Won 0" }));

    expect(await screen.findByRole("link", { name: /^Won One/ })).toBeTruthy();
    expect(screen.queryByRole("link", { name: /^Lead a/ })).toBeNull();
    expect(
      screen
        .getByRole("button", { name: "Won 0" })
        .getAttribute("aria-pressed"),
    ).toBe("true");
    expect(
      screen
        .getByRole("button", { name: "New 3" })
        .getAttribute("aria-pressed"),
    ).toBe("false");
    expect(screen.getByRole("button", { name: "All 4" })).toBeTruthy();
    expect(asked(fetchMock)).toEqual(["/api/leads", "/api/leads?status=won"]);
  });

  it("asks for the search once the typing pauses", async () => {
    const fetchMock = show({
      "/api/leads": () => ok(page([lead("x"), lead("y")])),
      "/api/leads?q=ada": () => ok(page([lead("a")])),
    });
    await screen.findByRole("link", { name: /^Lead y/ });

    const search = screen.getByRole("searchbox", { name: "Search leads" });
    fireEvent.change(search, { target: { value: "ad" } });
    // Still typing, within the pause: the word is not finished.
    await new Promise((resolve) => setTimeout(resolve, 100));
    fireEvent.change(search, { target: { value: "ada" } });

    expect(await screen.findByRole("link", { name: /^Lead a/ })).toBeTruthy();
    expect(screen.queryByRole("link", { name: /^Lead x/ })).toBeNull();
    expect(asked(fetchMock).slice(1)).toEqual(["/api/leads?q=ada"]);
  });

  it("asks for the search by the phone's digits, as they were typed", async () => {
    const fetchMock = show({
      "/api/leads": () => ok(page([lead("x")])),
      "/api/leads?q=%2B65+9123": () => ok(page([lead("a")])),
    });
    await screen.findByRole("link", { name: /^Lead x/ });

    fireEvent.change(screen.getByRole("searchbox", { name: "Search leads" }), {
      target: { value: " +65 9123 " },
    });

    expect(await screen.findByRole("link", { name: /^Lead a/ })).toBeTruthy();
    expect(asked(fetchMock)).toContain("/api/leads?q=%2B65+9123");
  });

  it("says no lead matches, for a search that finds none and for a status that has none", async () => {
    show({
      "/api/leads": () => ok(page([lead("a")])),
      "/api/leads?q=zzz": () => ok(page([])),
      "/api/leads?status=lost": () => ok(page([])),
    });
    const search = await screen.findByRole("searchbox", {
      name: "Search leads",
    });

    fireEvent.change(search, { target: { value: "zzz" } });
    expect(
      await screen.findByRole("heading", { name: "No matching leads" }),
    ).toBeTruthy();
    expect(
      screen.getByText("Try another search, or another status."),
    ).toBeTruthy();

    fireEvent.change(search, { target: { value: "" } });
    expect(await screen.findByRole("link", { name: /^Lead a/ })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Lost 0" }));
    expect(
      await screen.findByRole("heading", { name: "No matching leads" }),
    ).toBeTruthy();
  });

  it("loads a later page at the end of the list, with the status it was asked with", async () => {
    show({
      "/api/leads": () => ok(page([])),
      "/api/leads?status=new": () =>
        ok(page([lead("a"), lead("b")], "cursor-1")),
      "/api/leads?status=new&cursor=cursor-1": () => ok(page([lead("c")])),
    });
    await screen.findByRole("heading", { name: "No leads yet" });

    fireEvent.click(screen.getByRole("button", { name: "New 3" }));
    await screen.findByRole("link", { name: /^Lead b/ });
    fireEvent.click(screen.getByRole("button", { name: "Load more" }));

    expect(await screen.findByRole("link", { name: /^Lead c/ })).toBeTruthy();
    expect(leadsOnScreen()).toEqual(["Lead a", "Lead b", "Lead c"]);
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("keeps what it has, and says so, when a later page could not load", async () => {
    let attempts = 0;
    show({
      "/api/leads": () => ok(page([lead("a")], "cursor-1")),
      "/api/leads?cursor=cursor-1": () => {
        attempts += 1;
        return attempts === 1 ? unavailable() : ok(page([lead("b")]));
      },
    });
    await screen.findByRole("link", { name: /^Lead a/ });

    fireEvent.click(screen.getByRole("button", { name: "Load more" }));

    expect((await screen.findByRole("alert")).textContent).toBe(
      "The rest of the list did not load.",
    );
    expect(leadsOnScreen()).toEqual(["Lead a"]);

    fireEvent.click(screen.getByRole("button", { name: "Load more" }));

    expect(await screen.findByRole("link", { name: /^Lead b/ })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(leadsOnScreen()).toEqual(["Lead a", "Lead b"]);
  });

  it("leaves a later page unread once the filter changed while it loaded", async () => {
    const later = held();
    show({
      "/api/leads": () => ok(page([lead("a")], "cursor-1")),
      "/api/leads?cursor=cursor-1": () => later.response,
      "/api/leads?status=won": () =>
        ok(page([lead("w", { name: "Won One", status: "won" })])),
    });
    await screen.findByRole("link", { name: /^Lead a/ });

    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    expect(
      (screen.getByRole("button", { name: "Load more" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Won 0" }));
    expect(await screen.findByRole("link", { name: /^Won One/ })).toBeTruthy();

    const answer = ok(page([lead("b")]));
    later.release(answer);
    await taken(answer);

    expect(screen.queryByRole("link", { name: /^Lead / })).toBeNull();
  });

  it("says when the inbox could not load, and asks again", async () => {
    let attempts = 0;
    const fetchMock = show({
      "/api/leads": () => {
        attempts += 1;
        return attempts === 1 ? unavailable() : ok(page([lead("a")]));
      },
    });

    expect((await screen.findByRole("alert")).textContent).toBe(
      "Could not load the inbox.",
    );

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    expect(await screen.findByRole("link", { name: /^Lead a/ })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(asked(fetchMock)).toEqual(["/api/leads", "/api/leads"]);
  });

  it("leaves an answer unread once the ask has moved on", async () => {
    const late = held();
    const fetchMock = show({
      "/api/leads": () => ok(page([])),
      "/api/leads?status=won": () => late.response,
      "/api/leads?status=lost": () => ok(page([lead("l", { status: "lost" })])),
    });
    await screen.findByRole("heading", { name: "No leads yet" });

    fireEvent.click(screen.getByRole("button", { name: "Won 0" }));
    fireEvent.click(screen.getByRole("button", { name: "Lost 0" }));
    expect(await screen.findByRole("link", { name: /^Lead l/ })).toBeTruthy();

    const answer = ok(page([lead("w", { status: "won" })]));
    late.release(answer);
    await taken(answer);

    expect(leadsOnScreen()).toEqual(["Lead l"]);
    expect(asked(fetchMock)).toEqual([
      "/api/leads",
      "/api/leads?status=won",
      "/api/leads?status=lost",
    ]);
  });
});
