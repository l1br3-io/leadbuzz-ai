import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";

const SELLER = {
  id: "6f1d1c3e-2d1e-4a5b-9d1a-0c2b5a7d9e10",
  email: "ada@example.com",
  name: "Ada Lovelace",
  google_sub: null,
  created_at: "2026-12-21T00:00:00Z",
  updated_at: "2026-12-21T00:00:00Z",
};

const ADA_LEAD = {
  id: "9b2c7f4a-3c4d-4e5f-8a9b-1d2e3f4a5b6c",
  name: "Ada Lovelace",
  phone: "+6591234567",
  source: "web_form",
  campaign: null,
  status: "new",
  created_at: "2026-12-21T00:00:00Z",
};

const NO_LEADS = {
  leads: [],
  next_cursor: null,
  counts: { new: 0, contacted: 0, qualified: 0, won: 0, lost: 0 },
};

/** `ADA_LEAD` as its card answers: the list's lead, with what the person
 * wrote and what happened to it. */
const ADA_CARD = {
  ...ADA_LEAD,
  message: "Hi, I'm interested in the two-bedroom unit.",
  updated_at: ADA_LEAD.created_at,
  timeline: [
    {
      kind: "arrived",
      at: ADA_LEAD.created_at,
      source: "web_form",
      campaign: null,
    },
  ],
};

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function noContent(): Response {
  return new Response(null, { status: 204 });
}

function signedOut(): Response {
  return json(401, {
    error: { code: "unauthorized", message: "sign in required" },
  });
}

/** The API, with one answer per path; a path it has none for answers 404. */
function stubApi(answers: Record<string, () => Response>) {
  const fetchMock = vi.fn((path: string) =>
    (answers[String(path)] ?? (() => json(404, {})))(),
  );
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

function callsTo(fetchMock: ReturnType<typeof vi.fn>, path: string): number {
  return fetchMock.mock.calls.filter(([called]) => called === path).length;
}

/** The address bar, as its path and its query. */
function address(): string {
  return window.location.pathname + window.location.search;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.history.replaceState({}, "", "/");
});

describe("App", () => {
  it("renders the home shell at /", () => {
    stubApi({ "/api/me": signedOut });
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect(
      screen.getByRole("heading", { level: 1, name: /leadbuzz/i }),
    ).toBeTruthy();
  });

  it("renders the not-found view on an unknown path", () => {
    stubApi({});
    window.history.replaceState({}, "", "/no-such-page");
    render(<App />);

    expect(
      screen.getByRole("heading", { level: 1, name: /not found/i }),
    ).toBeTruthy();
    expect(screen.getByRole("link", { name: /home/i })).toBeTruthy();
  });
});

describe("the home", () => {
  it("offers Sign in to a guest, and asks for no leads", async () => {
    const fetchMock = stubApi({ "/api/me": signedOut });
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect(await screen.findByRole("link", { name: "Sign in" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Sign out" })).toBeNull();
    expect(screen.queryByRole("link", { name: "Settings" })).toBeNull();
    expect(callsTo(fetchMock, "/api/leads")).toBe(0);
  });

  it("is a seller's inbox: their leads, each the way to its card", async () => {
    stubApi({
      "/api/me": () => json(200, SELLER),
      "/api/leads": () =>
        json(200, {
          ...NO_LEADS,
          leads: [ADA_LEAD],
          counts: { ...NO_LEADS.counts, new: 1 },
        }),
    });
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect(
      (await screen.findByRole("link", { name: /ada lovelace/i })).getAttribute(
        "href",
      ),
    ).toBe(`/leads/${ADA_LEAD.id}`);
    expect(address()).toBe("/");
  });

  it("says so at once to a seller with no leads", async () => {
    stubApi({
      "/api/me": () => json(200, SELLER),
      "/api/leads": () => json(200, NO_LEADS),
    });
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect(
      await screen.findByRole("heading", { name: "No leads yet" }),
    ).toBeTruthy();
  });
});

describe("the header", () => {
  it("shows a seller's name, the way to settings, and sign-out", async () => {
    stubApi({
      "/api/me": () => json(200, SELLER),
      "/api/leads": () => json(200, NO_LEADS),
    });
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect((await screen.findByText(/Signed in as/)).textContent).toContain(
      "Ada Lovelace",
    );
    expect(screen.getByText(/Signed in as/).textContent).toContain(
      "ada@example.com",
    );
    expect(
      screen.getByRole("link", { name: "Settings" }).getAttribute("href"),
    ).toBe("/settings");
    expect(screen.getByRole("button", { name: "Sign out" })).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Sign in" })).toBeNull();
  });

  it("is on the settings page too, once, with the way back to the inbox", async () => {
    const fetchMock = stubApi({ "/api/me": () => json(200, SELLER) });
    window.history.replaceState({}, "", "/settings");
    render(<App />);

    await screen.findByRole("heading", { level: 1, name: "Settings" });
    const signedInAs = screen.getAllByText(/Signed in as/);
    expect(signedInAs).toHaveLength(1);
    expect(signedInAs[0]?.textContent).toContain("ada@example.com");
    expect(screen.getAllByRole("button", { name: "Sign out" })).toHaveLength(1);
    expect(
      screen.getByRole("link", { name: "leadbuzz" }).getAttribute("href"),
    ).toBe("/");
    expect(callsTo(fetchMock, "/api/leads")).toBe(0);
  });

  it("signs out on request, and is a guest's home again", async () => {
    let signedIn = true;
    const fetchMock = stubApi({
      "/api/me": () => (signedIn ? json(200, SELLER) : signedOut()),
      "/api/leads": () => json(200, NO_LEADS),
      "/api/auth/logout": () => {
        signedIn = false;
        return noContent();
      },
    });
    window.history.replaceState({}, "", "/");
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Sign out" }));

    expect(await screen.findByRole("link", { name: "Sign in" })).toBeTruthy();
    expect(callsTo(fetchMock, "/api/auth/logout")).toBe(1);
  });
});

describe("RequireSeller", () => {
  it("sends a guest on a protected page to /sign-in, asking to come back", async () => {
    stubApi({ "/api/me": signedOut });
    window.history.replaceState({}, "", "/settings");
    render(<App />);

    await waitFor(() => expect(address()).toBe("/sign-in?next=%2Fsettings"));
    expect(screen.getByLabelText("Email")).toBeTruthy();
  });

  it("keeps the query a guest was sent for", async () => {
    stubApi({ "/api/me": signedOut });
    window.history.replaceState({}, "", "/settings?section=account");
    render(<App />);

    await waitFor(() =>
      expect(address()).toBe("/sign-in?next=%2Fsettings%3Fsection%3Daccount"),
    );
  });

  it("shows the protected page to a seller", async () => {
    stubApi({ "/api/me": () => json(200, SELLER) });
    window.history.replaceState({}, "", "/settings");
    render(<App />);

    expect(
      await screen.findByRole("heading", { level: 1, name: "Settings" }),
    ).toBeTruthy();
    expect(address()).toBe("/settings");
  });

  it("does not take a failed check for a guest, and asks again", async () => {
    let reachable = false;
    const fetchMock = stubApi({
      "/api/me": () =>
        reachable
          ? json(200, SELLER)
          : json(503, {
              error: { code: "unavailable", message: "service unavailable" },
            }),
    });
    window.history.replaceState({}, "", "/settings");
    render(<App />);

    expect(
      await screen.findByRole("button", { name: "Try again" }),
    ).toBeTruthy();
    expect(address()).toBe("/settings");

    reachable = true;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    expect(
      await screen.findByRole("heading", { level: 1, name: "Settings" }),
    ).toBeTruthy();
    expect(callsTo(fetchMock, "/api/me")).toBe(2);
  });
});

describe("a link", () => {
  it("shows one control, posts once on it, and leaves the address bar", async () => {
    const fetchMock = stubApi({
      "/api/auth/magic-link/verify": () =>
        json(200, { seller: SELLER, next: "/settings" }),
      "/api/me": () => json(200, SELLER),
    });
    window.history.replaceState({}, "", "/sign-in?token=link-token");
    render(<App />);

    expect(
      await screen.findByRole("button", { name: "Continue" }),
    ).toBeTruthy();
    await waitFor(() => expect(address()).toBe("/sign-in"));
    expect(fetchMock).not.toHaveBeenCalled();
    expect(screen.getAllByRole("button")).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    await waitFor(() => expect(address()).toBe("/settings"));
    expect(callsTo(fetchMock, "/api/auth/magic-link/verify")).toBe(1);
    expect(
      await screen.findByRole("heading", { level: 1, name: "Settings" }),
    ).toBeTruthy();
  });
});

describe("a card", () => {
  // The card's page, and where the API answers for it.
  const page = `/leads/${ADA_LEAD.id}`;
  const card = `/api${page}`;

  it("is a page of its own at the lead's address, in the frame", async () => {
    const fetchMock = stubApi({
      "/api/me": () => json(200, SELLER),
      [card]: () => json(200, ADA_CARD),
    });
    window.history.replaceState({}, "", page);
    render(<App />);

    expect(
      await screen.findByRole("heading", { level: 1, name: "Ada Lovelace" }),
    ).toBeTruthy();
    expect(screen.getByText(ADA_CARD.message)).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Sign out" })).toHaveLength(1);
    expect(callsTo(fetchMock, "/api/leads")).toBe(0);
    expect(address()).toBe(page);
  });

  it("opens from the inbox", async () => {
    stubApi({
      "/api/me": () => json(200, SELLER),
      "/api/leads": () =>
        json(200, {
          ...NO_LEADS,
          leads: [ADA_LEAD],
          counts: { ...NO_LEADS.counts, new: 1 },
        }),
      [card]: () => json(200, ADA_CARD),
    });
    window.history.replaceState({}, "", "/");
    render(<App />);

    fireEvent.click(await screen.findByRole("link", { name: /ada lovelace/i }));

    expect(
      await screen.findByRole("heading", { level: 1, name: "Ada Lovelace" }),
    ).toBeTruthy();
    expect(address()).toBe(page);
  });
});
