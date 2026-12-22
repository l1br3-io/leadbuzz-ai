import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "../app/App";

const SELLER = {
  id: "6f1d1c3e-2d1e-4a5b-9d1a-0c2b5a7d9e10",
  email: "ada@example.com",
  name: "Ada Lovelace",
  google_sub: null,
  created_at: "2026-12-21T00:00:00Z",
  updated_at: "2026-12-21T00:00:00Z",
};

const BAD_NAME = "a name has 1 to 80 characters";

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

/** The API with one answer per call, as `METHOD /path` says it, and one
 * per path for the rest; a call it has none for answers 404. */
function stubApi(answers: Record<string, () => Response>) {
  const fetchMock = vi.fn((path: string, init?: RequestInit) => {
    const byCall = answers[`${init?.method ?? "GET"} ${String(path)}`];
    const byPath = answers[String(path)];
    return Promise.resolve((byCall ?? byPath ?? (() => json(404, {})))());
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

/** The calls to `METHOD /path`, each with its body parsed. */
function callsTo(fetchMock: ReturnType<typeof vi.fn>, call: string) {
  return fetchMock.mock.calls
    .map(([path, init]) => ({
      call: `${init?.method ?? "GET"} ${String(path)}`,
      body: JSON.parse(String(init?.body ?? "null")) as unknown,
    }))
    .filter((made) => made.call === call);
}

/** The address bar, as its path and its query. */
function address(): string {
  return window.location.pathname + window.location.search;
}

function signedInSettings(answers: Record<string, () => Response> = {}) {
  const fetchMock = stubApi({ "/api/me": () => json(200, SELLER), ...answers });
  window.history.replaceState({}, "", "/settings");
  render(<App />);
  return fetchMock;
}

function saveName(name: string) {
  fireEvent.change(screen.getByLabelText("Name"), {
    target: { value: name },
  });
  fireEvent.click(screen.getByRole("button", { name: "Save name" }));
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.history.replaceState({}, "", "/");
});

describe("the account page", () => {
  it("shows the seller, with no way to delete by accident", async () => {
    signedInSettings();

    expect(await screen.findByText("ada@example.com")).toBeTruthy();
    expect(screen.getByLabelText("Name")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Delete account" })).toBeTruthy();
    expect(
      (
        screen.getByRole("button", {
          name: "Delete account",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
  });

  it("lists the way to the lead form", async () => {
    signedInSettings();

    expect(
      (await screen.findByRole("link", { name: "Lead form" })).getAttribute(
        "href",
      ),
    ).toBe("/settings/form");
  });

  it("saves a valid name, and says so", async () => {
    const fetchMock = signedInSettings({
      "PATCH /api/me": () => json(200, { ...SELLER, name: "Grace Hopper" }),
    });
    await screen.findByLabelText("Name");

    saveName("Grace Hopper");

    expect((await screen.findByRole("status")).textContent).toContain("Saved");
    expect(callsTo(fetchMock, "PATCH /api/me")).toEqual([
      { call: "PATCH /api/me", body: { name: "Grace Hopper" } },
    ]);
  });

  it("shows the server's error for an invalid name", async () => {
    signedInSettings({
      "PATCH /api/me": () =>
        json(422, { error: { code: "validation_error", message: BAD_NAME } }),
    });
    await screen.findByLabelText("Name");

    saveName("   ");

    expect((await screen.findByRole("alert")).textContent).toContain(BAD_NAME);
    expect(screen.getByRole("button", { name: "Save name" })).toBeTruthy();
  });
});

describe("deleting the account", () => {
  it("stays disabled until the typed email is the seller's", async () => {
    signedInSettings();
    const confirm = await screen.findByLabelText("Type your email to confirm");
    const remove = screen.getByRole("button", {
      name: "Delete account",
    }) as HTMLButtonElement;

    fireEvent.change(confirm, { target: { value: "ada@" } });
    expect(remove.disabled).toBe(true);

    fireEvent.change(confirm, { target: { value: " Ada@Example.com " } });
    expect(remove.disabled).toBe(false);
  });

  it("deletes on the tap, and lands on a guest's home", async () => {
    let deleted = false;
    const fetchMock = stubApi({
      "/api/me": () => (deleted ? signedOut() : json(200, SELLER)),
      "DELETE /api/me": () => {
        deleted = true;
        return noContent();
      },
    });
    window.history.replaceState({}, "", "/settings");
    render(<App />);
    fireEvent.change(
      await screen.findByLabelText("Type your email to confirm"),
      {
        target: { value: "ada@example.com" },
      },
    );

    fireEvent.click(screen.getByRole("button", { name: "Delete account" }));

    await waitFor(() => expect(address()).toBe("/"));
    expect(await screen.findByRole("link", { name: "Sign in" })).toBeTruthy();
    expect(callsTo(fetchMock, "DELETE /api/me")).toHaveLength(1);
  });

  it("says when the server could not, and stays", async () => {
    signedInSettings({
      "DELETE /api/me": () =>
        json(503, {
          error: { code: "unavailable", message: "service unavailable" },
        }),
    });
    fireEvent.change(
      await screen.findByLabelText("Type your email to confirm"),
      {
        target: { value: "ada@example.com" },
      },
    );

    fireEvent.click(screen.getByRole("button", { name: "Delete account" }));

    expect((await screen.findByRole("alert")).textContent).toContain(
      "service unavailable",
    );
    expect(address()).toBe("/settings");
    expect(
      (
        screen.getByRole("button", {
          name: "Delete account",
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(false);
  });
});

describe("signing out from the account page", () => {
  it("ends the session and lands on a guest's home", async () => {
    let signedIn = true;
    const fetchMock = stubApi({
      "/api/me": () => (signedIn ? json(200, SELLER) : signedOut()),
      "POST /api/auth/logout": () => {
        signedIn = false;
        return noContent();
      },
    });
    window.history.replaceState({}, "", "/settings");
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: "Sign out" }));

    await waitFor(() => expect(address()).toBe("/"));
    expect(await screen.findByRole("link", { name: "Sign in" })).toBeTruthy();
    expect(callsTo(fetchMock, "POST /api/auth/logout")).toHaveLength(1);
  });
});
