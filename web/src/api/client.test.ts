import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, api } from "./client";

const GENERIC_MESSAGE = "something went wrong; try again";

function envelope(code: string, message: string): string {
  return JSON.stringify({ error: { code, message, request_id: "req_1" } });
}

/** An answer as the server would give it: JSON when there is a body. */
function answer(
  status: number,
  body?: string,
  headers: Record<string, string> = {},
): Response {
  return new Response(body ?? null, {
    status,
    headers:
      body === undefined
        ? headers
        : { "content-type": "application/json", ...headers },
  });
}

function stubFetch(...answers: Array<Response | Error>) {
  const fetchMock = vi.fn();
  for (const next of answers) {
    if (next instanceof Error) {
      fetchMock.mockRejectedValueOnce(next);
    } else {
      fetchMock.mockResolvedValueOnce(next);
    }
  }
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

/** The one call `fetch` got, as its path and its init. */
function call(fetchMock: ReturnType<typeof vi.fn>, index = 0) {
  const [path, init] = fetchMock.mock.calls[index] ?? [];
  const request = new Request(new URL(String(path), "http://localhost"), init);
  return { path: String(path), method: request.method, request };
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("api", () => {
  it("reads an answer as JSON, with the session's cookie", async () => {
    const fetchMock = stubFetch(answer(200, JSON.stringify({ id: "s1" })));

    await expect(api.get<{ id: string }>("/api/me")).resolves.toEqual({
      id: "s1",
    });

    const { path, method, request } = call(fetchMock);
    expect(path).toBe("/api/me");
    expect(method).toBe("GET");
    expect(request.credentials).toBe("same-origin");
  });

  it("sends a body as JSON", async () => {
    const fetchMock = stubFetch(
      answer(202, JSON.stringify({ email: "ada@example.com" })),
    );
    void fetchMock;

    await expect(
      api.post<{ email: string }>("/api/auth/magic-link", {
        email: "ada@example.com",
      }),
    ).resolves.toEqual({ email: "ada@example.com" });

    const { path, method, request } = call(fetchMock);
    expect(path).toBe("/api/auth/magic-link");
    expect(method).toBe("POST");
    expect(request.headers.get("content-type")).toBe("application/json");
    expect(request.credentials).toBe("same-origin");
    await expect(request.json()).resolves.toEqual({
      email: "ada@example.com",
    });
  });

  it("sends no body when there is none to send", async () => {
    const fetchMock = stubFetch(answer(204));

    await api.post("/api/auth/logout");

    const { method, request } = call(fetchMock);
    expect(method).toBe("POST");
    expect(request.headers.has("content-type")).toBe(false);
  });

  it("patches and deletes with their methods", async () => {
    const fetchMock = stubFetch(
      answer(200, JSON.stringify({ id: "s1", name: "Ada" })),
      answer(204),
    );

    await expect(api.patch("/api/me", { name: "Ada" })).resolves.toEqual({
      id: "s1",
      name: "Ada",
    });
    await expect(api.delete("/api/me")).resolves.toBeUndefined();

    expect(call(fetchMock, 0).method).toBe("PATCH");
    expect(call(fetchMock, 1).method).toBe("DELETE");
  });

  it("answers undefined for an answer without a JSON body", async () => {
    stubFetch(answer(204), new Response("", { status: 200 }));

    await expect(api.post("/api/auth/logout")).resolves.toBeUndefined();
    await expect(api.get("/api/nothing")).resolves.toBeUndefined();
  });
});

describe("ApiError", () => {
  it("is thrown for a non-2xx answer, with what the envelope says", async () => {
    stubFetch(
      answer(422, envelope("validation_error", "enter a valid email address")),
    );

    const failure = await api
      .post("/api/auth/magic-link", {})
      .catch((error: unknown) => error);

    expect(failure).toBeInstanceOf(ApiError);
    expect(failure).toBeInstanceOf(Error);
    expect(failure).toMatchObject({
      status: 422,
      code: "validation_error",
      message: "enter a valid email address",
      retryAfter: null,
    });
  });

  it("carries the wait of a 429 as `Retry-After` gives it, in seconds", async () => {
    stubFetch(
      answer(429, envelope("rate_limited", "too many requests"), {
        "retry-after": "37",
      }),
    );

    await expect(api.post("/api/auth/magic-link", {})).rejects.toMatchObject({
      status: 429,
      code: "rate_limited",
      retryAfter: 37,
    });
  });

  it("is thrown for an answer that is not the envelope", async () => {
    stubFetch(answer(502, "<html>bad gateway</html>"));

    await expect(api.get("/api/me")).rejects.toMatchObject({
      status: 502,
      code: "unknown",
      message: GENERIC_MESSAGE,
    });
  });

  it("is thrown when the request never arrives", async () => {
    stubFetch(new TypeError("Failed to fetch"));

    await expect(api.get("/api/me")).rejects.toMatchObject({
      status: 0,
      code: "network",
      message: GENERIC_MESSAGE,
    });
  });
});
