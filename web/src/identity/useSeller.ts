import { useCallback, useEffect, useState } from "react";
import { ApiError, api, asApiError } from "../api/client";
import type { Seller } from "../api/types/Seller";

/** Who is signed in, as the last reading of `/api/me` says. A reading can
 * fail without anyone being a guest: a server that cannot be reached says
 * nothing about the session, so that is its own answer. */
export type WhoIsSignedIn =
  | { status: "checking" }
  | { status: "seller"; seller: Seller }
  | { status: "guest" }
  | { status: "failed"; error: ApiError };

/** Reads who is signed in from `GET /api/me`, and reads again whenever
 * `refresh` is called: after a sign-out, the server is asked, not assumed. */
export function useSeller(): { who: WhoIsSignedIn; refresh: () => void } {
  const [who, setWho] = useState<WhoIsSignedIn>({ status: "checking" });

  // `read` is its own function, stable, so that the effect below and
  // `refresh` ask the same way.
  const read = useCallback(() => {
    let current = true;
    api.get<Seller>("/api/me").then(
      (seller) => {
        if (current) {
          setWho({ status: "seller", seller });
        }
      },
      (error: unknown) => {
        if (!current) {
          return;
        }
        if (error instanceof ApiError && error.status === 401) {
          setWho({ status: "guest" });
        } else {
          setWho({ status: "failed", error: asApiError(error) });
        }
      },
    );
    return () => {
      current = false;
    };
  }, []);

  useEffect(() => read(), [read]);

  const refresh = useCallback(() => {
    setWho({ status: "checking" });
    read();
  }, [read]);

  return { who, refresh };
}
