import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "../app/App";

const SLUG = "abcdefghijklmnop";
const PAGE = `/f/${SLUG}`;
const READ = `/api/public/forms/${SLUG}`;
const SUBMIT = `${READ}/leads`;

/** The seller whose form the page is, and the id this page view was given. */
const SELLER_NAME = "Ada Lovelace";
const SUBMISSION_ID = "019a2f3e-7b1c-7d4e-9f60-1234567890ab";

/** The server's words for what is wrong with a submission. */
const BAD_NAME = "a name has 1 to 100 characters";
const BAD_PHONE = "Include the country code, for example +65 9123 4567";
const BAD_MESSAGE = "a message has at most 2000 characters";

function json(status: number, body: unknown, headers?: HeadersInit) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });
}

/** What the public read answers: whose form it is, and the view's id. */
function thePage(): Response {
  return json(200, { seller_name: SELLER_NAME, submission_id: SUBMISSION_ID });
}

function accepted(): Response {
  return new Response(null, { status: 202 });
}

function notFound(): Response {
  return json(404, { error: { code: "not_found", message: "not found" } });
}

function unavailable(): Response {
  return json(503, {
    error: { code: "unavailable", message: "service unavailable" },
  });
}

/** The limit's answer: 429, with the wait in `Retry-After` as the server
 * gives it, in seconds. */
function limited(seconds: number): Response {
  return json(
    429,
    {
      error: {
        code: "rate_limited",
        message: `too many requests, retry after ${seconds}s`,
      },
    },
    { "retry-after": String(seconds) },
  );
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

/** Every path the API was asked for, in order. */
function asked(fetchMock: ReturnType<typeof vi.fn>): string[] {
  return fetchMock.mock.calls.map(([path]) => String(path));
}

/** The address bar, as its path and its query. */
function address(): string {
  return window.location.pathname + window.location.search;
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

/** The form at its address, read and shown, asking the API as `answers`
 * says. */
async function openForm(answers: Record<string, Answer> = {}) {
  const fetchMock = stubApi({ [READ]: thePage, ...answers });
  window.history.replaceState({}, "", PAGE);
  render(<App />);
  await screen.findByRole("button", { name: "Send" });
  return fetchMock;
}

/** The form opened at its address, before its read has answered. */
function opening(answers: Record<string, Answer>) {
  const fetchMock = stubApi(answers);
  window.history.replaceState({}, "", PAGE);
  render(<App />);
  return fetchMock;
}

function type(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
}

function send() {
  fireEvent.click(screen.getByRole("button", { name: "Send" }));
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.history.replaceState({}, "", "/");
});

describe("the public form page", () => {
  it("is a page of its own at /f/:slug, for anyone: the seller's name and the three fields", async () => {
    const fetchMock = await openForm();

    expect(
      screen.getByRole("heading", { level: 1, name: SELLER_NAME }),
    ).toBeTruthy();
    expect(screen.getByLabelText("Name")).toBeTruthy();
    expect(screen.getByLabelText("Phone number")).toBeTruthy();
    expect(screen.getByLabelText("Message (optional)")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Sign out" })).toBeNull();
    expect(asked(fetchMock)).toEqual([READ]);
    expect(address()).toBe(PAGE);
  });

  it("hides its honeypot", async () => {
    await openForm();

    expect(screen.getAllByRole("textbox").map((box) => box.id)).toEqual([
      "name",
      "phone",
      "message",
    ]);
    const honeypot = document.querySelector(
      'input[name="company"]',
    ) as HTMLInputElement;
    expect(honeypot.hidden).toBe(true);
    expect(honeypot.tabIndex).toBe(-1);
  });

  it("says a phone with no country code and an empty name are wrong, before anything is sent", async () => {
    const fetchMock = await openForm();

    type("Phone number", "9123 4567");
    send();

    expect(screen.getByText(BAD_PHONE)).toBeTruthy();
    expect(screen.getByText(BAD_NAME)).toBeTruthy();
    expect(asked(fetchMock)).toEqual([READ]);
  });

  it("says a phone with letters in it, or one too long, is wrong the same way", async () => {
    await openForm();
    type("Name", "Grace Hopper");

    type("Phone number", "+65 9123 456a");
    send();
    expect(screen.getByText(BAD_PHONE)).toBeTruthy();

    type("Phone number", "+1234567890123456");
    send();
    expect(screen.getByText(BAD_PHONE)).toBeTruthy();
  });

  it("says a message over 2000 characters is wrong, and takes one exactly that long", async () => {
    const fetchMock = await openForm({
      [`POST ${SUBMIT}`]: () => accepted(),
    });
    type("Name", "Grace Hopper");
    type("Phone number", "+65 9123 4567");

    type("Message (optional)", "a".repeat(2001));
    send();
    expect(screen.getByText(BAD_MESSAGE)).toBeTruthy();
    expect(asked(fetchMock)).toEqual([READ]);

    type("Message (optional)", "a".repeat(2000));
    send();
    await screen.findByText("Thank you.");
  });

  it("sends what was typed with the page's own id, and says thanks", async () => {
    const fetchMock = await openForm({
      [`POST ${SUBMIT}`]: () => accepted(),
    });
    type("Name", "Grace Hopper");
    type("Phone number", "+65 9123 4567");
    type("Message (optional)", "Is the workshop still open?");

    send();

    expect((await screen.findByRole("status")).textContent).toContain(
      "Thank you.",
    );
    expect(callsTo(fetchMock, `POST ${SUBMIT}`)).toEqual([
      {
        call: `POST ${SUBMIT}`,
        body: {
          name: "Grace Hopper",
          phone: "+65 9123 4567",
          message: "Is the workshop still open?",
          submission_id: SUBMISSION_ID,
          company: "",
        },
      },
    ]);
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  });

  it("sends once for taps that land while the first is on its way", async () => {
    const post = held();
    const fetchMock = await openForm({
      [`POST ${SUBMIT}`]: () => post.response,
    });
    type("Name", "Grace Hopper");
    type("Phone number", "+65 9123 4567");
    const button = screen.getByRole("button", { name: "Send" });

    fireEvent.click(button);
    fireEvent.click(button);

    expect(callsTo(fetchMock, `POST ${SUBMIT}`)).toHaveLength(1);

    post.release(accepted());

    expect(await screen.findByText("Thank you.")).toBeTruthy();
  });

  it("shows the wait when the address is over the limit, and keeps what was typed", async () => {
    await openForm({ [`POST ${SUBMIT}`]: () => limited(37) });
    type("Name", "Grace Hopper");
    type("Phone number", "+65 9123 4567");

    send();

    expect((await screen.findByRole("alert")).textContent).toBe(
      "Too many submissions from this address. Try again in 37 seconds.",
    );
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe(
      "Grace Hopper",
    );
    expect(screen.getByRole("button", { name: "Send" })).toBeTruthy();
  });

  it("shows not found for a link that no form is at", async () => {
    opening({ [READ]: () => notFound() });

    expect(
      (await screen.findByRole("heading", { level: 1, name: "Form not found" }))
        .textContent,
    ).toBe("Form not found");
    expect(screen.getByText("No form is at this address.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  });

  it("shows not found when the form is switched off under an open page", async () => {
    await openForm({ [`POST ${SUBMIT}`]: () => notFound() });
    type("Name", "Grace Hopper");
    type("Phone number", "+65 9123 4567");

    send();

    expect(
      await screen.findByRole("heading", { level: 1, name: "Form not found" }),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  });

  it("says what the server said, for a refusal the page did not see coming", async () => {
    await openForm({
      [`POST ${SUBMIT}`]: () =>
        json(422, { error: { code: "validation_error", message: BAD_PHONE } }),
    });
    type("Name", "Grace Hopper");
    type("Phone number", "+65 9123 4567");

    send();

    expect((await screen.findByRole("alert")).textContent).toBe(BAD_PHONE);
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe(
      "Grace Hopper",
    );
  });

  it("says when the form could not load, and asks again", async () => {
    let attempts = 0;
    const fetchMock = opening({
      [READ]: () => {
        attempts += 1;
        return attempts === 1 ? unavailable() : thePage();
      },
    });

    expect((await screen.findByRole("alert")).textContent).toBe(
      "Could not load the form.",
    );

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    expect(await screen.findByRole("button", { name: "Send" })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(callsTo(fetchMock, `GET ${READ}`)).toHaveLength(2);
  });
});
