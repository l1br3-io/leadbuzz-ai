import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MagicLinkConfirm, MagicLinkForm, SignInPage } from "./SignInPage";

const SELLER = {
  id: "6f1d1c3e-2d1e-4a5b-9d1a-0c2b5a7d9e10",
  email: "ada@example.com",
  name: "Ada",
  google_sub: null,
  created_at: "2026-12-21T00:00:00Z",
  updated_at: "2026-12-21T00:00:00Z",
};

const LINK_NOT_USABLE = "this link is not valid; ask for a new one";

function answer(
  status: number,
  body?: unknown,
  headers: Record<string, string> = {},
): Response {
  return new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers:
      body === undefined
        ? headers
        : { "content-type": "application/json", ...headers },
  });
}

function refused(status: number, message: string): Response {
  return answer(status, { error: { code: "validation_error", message } });
}

/** The API with Google off: `GET /api/auth/config` always says so, and the
 * answers given are for every other call, in order. */
function stubFetch(...answers: Array<Response | Error>) {
  const queue = [...answers];
  const fetchMock = vi.fn((path: string) => {
    if (path === "/api/auth/config") {
      return Promise.resolve(answer(200, { google: null }));
    }
    const next = queue.shift();
    return next instanceof Error ? Promise.reject(next) : Promise.resolve(next);
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

/** What the `index`th call for a link was: its path, and its body parsed. */
function sent(fetchMock: ReturnType<typeof vi.fn>, index = 0) {
  const calls = fetchMock.mock.calls.filter(([path]) =>
    String(path).startsWith("/api/auth/magic-link"),
  );
  const [path, init] = calls[index] ?? [];
  return {
    path: String(path),
    method: String(init?.method ?? "GET"),
    body: JSON.parse(String(init?.body ?? "null")) as unknown,
  };
}

/** Where the router is now, as its path and its query. */
function Where() {
  const location = useLocation();
  return (
    <output data-testid="where">
      {location.pathname}
      {location.search}
    </output>
  );
}

/** The sign-in route, at `path`. */
function renderSignIn(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <Where />
      <Routes>
        <Route path="/sign-in" element={<SignInPage />} />
      </Routes>
    </MemoryRouter>,
  );
}

function renderConfirm() {
  return render(
    <MemoryRouter initialEntries={["/sign-in"]}>
      <Where />
      <MagicLinkConfirm token="link-token" />
    </MemoryRouter>,
  );
}

function askForALink(email = "ada@example.com") {
  fireEvent.change(screen.getByLabelText("Email"), {
    target: { value: email },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send a sign-in link" }));
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("MagicLinkForm", () => {
  it("asks for a link for the address, and shows the sent state on 202", async () => {
    const fetchMock = stubFetch(answer(202, { email: "ada@example.com" }));
    render(<MagicLinkForm next={null} />);

    askForALink();

    const status = await screen.findByRole("status");
    expect(status.textContent).toContain("Check your email");
    expect(status.textContent).toContain("ada@example.com");
    expect(screen.queryByLabelText("Email")).toBeNull();
    expect(sent(fetchMock)).toEqual({
      path: "/api/auth/magic-link",
      method: "POST",
      body: { email: "ada@example.com", next: null },
    });
  });

  it("sends a safe `next` along, and none for one that is not", async () => {
    const fetchMock = stubFetch(
      answer(202, { email: "ada@example.com" }),
      answer(202, { email: "ada@example.com" }),
    );

    const first = render(<MagicLinkForm next="/settings" />);
    askForALink();
    await screen.findByRole("status");
    first.unmount();

    render(<MagicLinkForm next="https://evil.example/" />);
    askForALink();
    await screen.findByRole("status");

    expect(sent(fetchMock, 0).body).toEqual({
      email: "ada@example.com",
      next: "/settings",
    });
    expect(sent(fetchMock, 1).body).toEqual({
      email: "ada@example.com",
      next: null,
    });
  });

  it("shows the wait on 429, and keeps the form", async () => {
    stubFetch(
      answer(
        429,
        { error: { code: "rate_limited", message: "too many requests" } },
        { "retry-after": "37" },
      ),
    );
    render(<MagicLinkForm next={null} />);

    askForALink();

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("37 seconds");
    expect(
      screen.getByRole("button", { name: "Send a sign-in link" }),
    ).toBeTruthy();
  });

  it("shows a 422's message, and keeps the form", async () => {
    stubFetch(refused(422, "enter a valid email address"));
    render(<MagicLinkForm next={null} />);

    // An address a browser accepts as one, and the server does not.
    askForALink("ada@example");

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("enter a valid email address");
    expect(screen.getByLabelText("Email")).toBeTruthy();
  });
});

describe("MagicLinkConfirm", () => {
  it("is one control, and posts the token once on its tap", async () => {
    const fetchMock = stubFetch(
      answer(200, { seller: SELLER, next: "/settings" }),
    );
    renderConfirm();

    const button = screen.getByRole("button", { name: "Continue" });
    expect(screen.getAllByRole("button")).toHaveLength(1);
    expect(screen.queryByLabelText("Email")).toBeNull();
    expect(fetchMock).not.toHaveBeenCalled();

    fireEvent.click(button);
    fireEvent.click(button);

    await waitFor(() =>
      expect(screen.getByTestId("where").textContent).toBe("/settings"),
    );
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(sent(fetchMock)).toEqual({
      path: "/api/auth/magic-link/verify",
      method: "POST",
      body: { token: "link-token" },
    });
  });

  it.each(["//evil.example/", "https://evil.example/", null])(
    "goes to `/` when the answer's next is %s",
    async (next) => {
      stubFetch(answer(200, { seller: SELLER, next }));
      renderConfirm();

      fireEvent.click(screen.getByRole("button", { name: "Continue" }));

      await waitFor(() =>
        expect(screen.getByTestId("where").textContent).toBe("/"),
      );
    },
  );

  it("shows the server's answer for a dead link, and the form to ask again", async () => {
    stubFetch(refused(422, LINK_NOT_USABLE));
    renderConfirm();

    fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(LINK_NOT_USABLE);
    expect(screen.getByLabelText("Email")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
  });

  it("keeps the control when the request never arrived", async () => {
    stubFetch(
      new TypeError("Failed to fetch"),
      answer(200, { seller: SELLER, next: null }),
    );
    renderConfirm();

    fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("try again");
    expect(screen.getByTestId("where").textContent).toBe("/sign-in");

    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await waitFor(() =>
      expect(screen.getByTestId("where").textContent).toBe("/"),
    );
  });
});

describe("SignInPage", () => {
  it("reads the token off the address at once, and asks nothing", () => {
    const fetchMock = stubFetch();
    renderSignIn("/sign-in?token=link-token&next=%2Fsettings");

    expect(screen.getByRole("button", { name: "Continue" })).toBeTruthy();
    expect(screen.getByTestId("where").textContent).toBe("/sign-in");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("is the form when the address carries no token", () => {
    stubFetch();
    renderSignIn("/sign-in?next=%2Fsettings");

    expect(screen.getByLabelText("Email")).toBeTruthy();
    expect(screen.getByTestId("where").textContent).toBe(
      "/sign-in?next=%2Fsettings",
    );
  });
});
