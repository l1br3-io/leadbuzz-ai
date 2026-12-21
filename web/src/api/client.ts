/**
 * The typed API client every feature uses. Every call goes to this origin
 * with the session's cookie, and anything but a 2xx answer throws an
 * `ApiError`.
 */

/** Said when the server's own message cannot be had. */
const GENERIC_FAILURE = "something went wrong; try again";

/** The code of an answer that did not carry the server's envelope. */
const UNKNOWN_ANSWER = "unknown";

/** What a call that did not succeed throws, always: a non-2xx answer, an
 * answer that is not the server's error envelope, or a request that never
 * arrived. `status` is 0 for the last, `code` is the envelope's, and
 * `retryAfter` is the seconds `Retry-After` gave, when it gave any. */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly retryAfter: number | null = null,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

/** `error` as an `ApiError`, so that a caller's catch has one shape to
 * handle: anything else is a fault in this code, and is said the generic way. */
export function asApiError(error: unknown): ApiError {
  if (error instanceof ApiError) {
    return error;
  }
  return new ApiError(0, UNKNOWN_ANSWER, GENERIC_FAILURE);
}

interface Api {
  get<T>(path: string): Promise<T>;
  post<T>(path: string, body?: unknown): Promise<T>;
  patch<T>(path: string, body: unknown): Promise<T>;
  delete(path: string): Promise<void>;
}

async function send<T>(
  path: string,
  method: string,
  body?: unknown,
): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, {
      method,
      credentials: "same-origin",
      ...(body === undefined
        ? {}
        : {
            headers: { "content-type": "application/json" },
            body: JSON.stringify(body),
          }),
    });
  } catch {
    throw new ApiError(0, "network", GENERIC_FAILURE);
  }
  if (!response.ok) {
    throw await failure(response);
  }
  return (await read(response)) as T;
}

/** An answer's JSON, and undefined when it has no body to read. */
async function read(response: Response): Promise<unknown> {
  if (
    response.status === 204 ||
    !response.headers.get("content-type")?.includes("json")
  ) {
    return undefined;
  }
  try {
    return await response.json();
  } catch {
    throw new ApiError(response.status, UNKNOWN_ANSWER, GENERIC_FAILURE);
  }
}

async function failure(response: Response): Promise<ApiError> {
  // `Number` makes an absent or malformed header 0 or NaN, and neither is a wait.
  const retryAfter = Number(response.headers.get("retry-after")) || null;
  let code = UNKNOWN_ANSWER;
  let message = GENERIC_FAILURE;
  try {
    const body = (await response.json()) as {
      error?: { code?: unknown; message?: unknown };
    } | null;
    if (
      typeof body?.error?.code === "string" &&
      typeof body.error.message === "string"
    ) {
      code = body.error.code;
      message = body.error.message;
    }
  } catch {
    // Not the envelope: a proxy's page, or nothing. The generic answer stays.
  }
  return new ApiError(response.status, code, message, retryAfter);
}

// Same-origin cookies on every call; non-2xx answers throw ApiError.
export const api = {
  get: <T>(path: string) => send<T>(path, "GET"),
  post: <T>(path: string, body?: unknown) => send<T>(path, "POST", body),
  patch: <T>(path: string, body: unknown) => send<T>(path, "PATCH", body),
  delete: (path: string) => send<void>(path, "DELETE"),
} satisfies Api;
