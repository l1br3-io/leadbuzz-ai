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
  it("offers Sign in to a guest, and nothing of an account", async () => {
    stubApi({ "/api/me": signedOut });
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect(await screen.findByRole("link", { name: "Sign in" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Sign out" })).toBeNull();
    expect(screen.queryByRole("link", { name: "Settings" })).toBeNull();
  });

  it("shows a seller's name, the way to settings, and sign-out", async () => {
    stubApi({ "/api/me": () => json(200, SELLER) });
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect((await screen.findByText(/Signed in as/)).textContent).toContain(
      "Ada Lovelace",
    );
    expect(screen.getByText(/Signed in as/).textContent).toContain(
      "ada@example.com",
    );
    expect(screen.getByRole("link", { name: "Settings" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sign out" })).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Sign in" })).toBeNull();
  });

  it("signs out on request, and is a guest's home again", async () => {
    let signedIn = true;
    const fetchMock = stubApi({
      "/api/me": () => (signedIn ? json(200, SELLER) : signedOut()),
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
