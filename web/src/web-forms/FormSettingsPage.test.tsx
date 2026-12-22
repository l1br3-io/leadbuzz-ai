import { cleanup, fireEvent, render, screen } from "@testing-library/react";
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

const SLUG = "abcdefghijklmnop";
const PATH = `/f/${SLUG}`;

/** The form's link: the origin the page is served from, then its path. */
const LINK = `${window.location.origin}${PATH}`;

const ON = "The form is on. Anyone with the link can fill it in.";
const OFF = "The form is off. Its link shows a page that is not found.";
const COPY_FAILURE =
  "Could not copy the link. Press and hold the link to copy it.";

/** The seller's form, on or off as `enabled` says. */
function form(enabled: boolean) {
  return { slug: SLUG, path: PATH, enabled };
}

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function noContent(): Response {
  return new Response(null, { status: 204 });
}

function unavailable(): Response {
  return json(503, {
    error: { code: "unavailable", message: "service unavailable" },
  });
}

/** One answer of the API's: ready now, or one a test holds back to let go. */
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

/** The clipboard, with `write` as its `writeText`. jsdom has none, so a
 * test that copies gives it one. */
function stubClipboard(write: () => Promise<void>) {
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: write },
    configurable: true,
  });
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

/** The seller's form page, signed in, asking the API as `answers` says. */
function signedInForm(answers: Record<string, Answer>) {
  const fetchMock = stubApi({
    "/api/me": () => json(200, SELLER),
    ...answers,
  });
  window.history.replaceState({}, "", "/settings/form");
  render(<App />);
  return fetchMock;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(navigator, "clipboard");
  window.history.replaceState({}, "", "/");
});

describe("the lead form page", () => {
  it("is a page of its own at /settings/form, in the frame", async () => {
    const fetchMock = signedInForm({
      "/api/form": () => json(200, form(true)),
    });

    expect(
      await screen.findByRole("heading", { level: 1, name: "Lead form" }),
    ).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Sign out" })).toHaveLength(1);
    expect(callsTo(fetchMock, "GET /api/form")).toHaveLength(1);
    expect(address()).toBe("/settings/form");
  });

  it("shows the form's link, as this origin and its path", async () => {
    signedInForm({ "/api/form": () => json(200, form(true)) });

    const link = await screen.findByRole("link", { name: LINK });

    expect(link.getAttribute("href")).toBe(LINK);
  });

  it("says when the form could not load, and asks again", async () => {
    let attempts = 0;
    const fetchMock = signedInForm({
      "/api/form": () => {
        attempts += 1;
        return attempts === 1 ? unavailable() : json(200, form(true));
      },
    });

    expect((await screen.findByRole("alert")).textContent).toBe(
      "Could not load the form.",
    );

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    expect(await screen.findByRole("link", { name: LINK })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(callsTo(fetchMock, "GET /api/form")).toHaveLength(2);
  });
});

describe("copying the link", () => {
  it("copies the link to the clipboard, and says so", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    stubClipboard(writeText);
    signedInForm({ "/api/form": () => json(200, form(true)) });
    await screen.findByRole("link", { name: LINK });

    fireEvent.click(screen.getByRole("button", { name: "Copy link" }));

    expect(await screen.findByText("Copied")).toBeTruthy();
    expect(writeText).toHaveBeenCalledWith(LINK);
  });

  it("says when the browser refused, and the link stays to copy by hand", async () => {
    stubClipboard(() =>
      Promise.reject(
        new DOMException("The request is not allowed", "NotAllowedError"),
      ),
    );
    signedInForm({ "/api/form": () => json(200, form(true)) });
    await screen.findByRole("link", { name: LINK });

    fireEvent.click(screen.getByRole("button", { name: "Copy link" }));

    expect((await screen.findByRole("alert")).textContent).toBe(COPY_FAILURE);
    expect(screen.queryByText("Copied")).toBeNull();
    expect(screen.getByRole("link", { name: LINK })).toBeTruthy();
  });

  it("says the same to a browser with no clipboard, as one outside a secure context has none", async () => {
    // No clipboard is given: jsdom has none of its own.
    signedInForm({ "/api/form": () => json(200, form(true)) });
    await screen.findByRole("link", { name: LINK });

    fireEvent.click(screen.getByRole("button", { name: "Copy link" }));

    expect((await screen.findByRole("alert")).textContent).toBe(COPY_FAILURE);
  });
});

describe("the form's switch", () => {
  it("turns the form off, and the page shows it off", async () => {
    const fetchMock = signedInForm({
      "/api/form": () => json(200, form(true)),
      "PATCH /api/form": () => noContent(),
    });
    await screen.findByText(ON);

    fireEvent.click(screen.getByRole("button", { name: "Turn off" }));

    expect(await screen.findByText(OFF)).toBeTruthy();
    expect(screen.queryByText(ON)).toBeNull();
    expect(screen.getByRole("button", { name: "Turn on" })).toBeTruthy();
    expect(callsTo(fetchMock, "PATCH /api/form")).toEqual([
      { call: "PATCH /api/form", body: { enabled: false } },
    ]);
  });

  it("turns the form on again", async () => {
    const fetchMock = signedInForm({
      "/api/form": () => json(200, form(false)),
      "PATCH /api/form": () => noContent(),
    });
    await screen.findByText(OFF);

    fireEvent.click(screen.getByRole("button", { name: "Turn on" }));

    expect(await screen.findByText(ON)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Turn off" })).toBeTruthy();
    expect(callsTo(fetchMock, "PATCH /api/form")).toEqual([
      { call: "PATCH /api/form", body: { enabled: true } },
    ]);
  });

  it("keeps the form as it was, and says why, when it could not be switched", async () => {
    signedInForm({
      "/api/form": () => json(200, form(true)),
      "PATCH /api/form": () => unavailable(),
    });
    await screen.findByText(ON);

    fireEvent.click(screen.getByRole("button", { name: "Turn off" }));

    expect((await screen.findByRole("alert")).textContent).toContain(
      "service unavailable",
    );
    expect(screen.getByText(ON)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Turn off" })).toBeTruthy();
  });

  it("sends one switch for taps that land while the first is on its way", async () => {
    const patch = held();
    const fetchMock = signedInForm({
      "/api/form": () => json(200, form(true)),
      "PATCH /api/form": () => patch.response,
    });
    await screen.findByText(ON);

    fireEvent.click(screen.getByRole("button", { name: "Turn off" }));
    fireEvent.click(screen.getByRole("button", { name: "Turn off" }));

    expect(callsTo(fetchMock, "PATCH /api/form")).toHaveLength(1);

    patch.release(noContent());

    expect(await screen.findByText(OFF)).toBeTruthy();
  });
});
