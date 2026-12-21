import { useEffect, useState } from "react";
import { api } from "../api/client";
import type { AuthConfig } from "../api/types/AuthConfig";

/** Google's script, which draws the button and carries its answer to our
 * server. The content security policy lets through this one URL of Google's,
 * and the origins its button needs. */
const CLIENT_SCRIPT = "https://accounts.google.com/gsi/client";

/** Google's "Sign in with Google" button, on the page's own origin and in
 * redirect mode: Google posts the credential to `/api/auth/google` on this
 * origin, and the server answers with a session and the way to `/`. It is
 * drawn only where the server says Google is on; anywhere else it is
 * nothing, not a gap. */
export function GoogleButton() {
  const [clientId, setClientId] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    api.get<AuthConfig>("/api/auth/config").then(
      (config) => {
        if (current) {
          setClientId(config.google);
        }
      },
      // Not told whether Google is on: nothing is drawn.
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, []);

  // The script is added after the element it configures is on the page,
  // since it reads that element as it loads.
  useEffect(() => {
    if (clientId === null) {
      return;
    }
    const script = document.createElement("script");
    script.src = CLIENT_SCRIPT;
    script.async = true;
    document.head.append(script);
    return () => {
      script.remove();
    };
  }, [clientId]);

  if (clientId === null) {
    return null;
  }

  return (
    <div className="flex flex-col gap-4">
      {/* Google reads its configuration off this element by its id. */}
      <div
        id="g_id_onload"
        data-client_id={clientId}
        data-ux_mode="redirect"
        data-login_uri={`${window.location.origin}/api/auth/google`}
        data-auto_prompt="false"
      />
      <div className="g_id_signin w-fit" data-type="standard" />
      <p className="text-center text-neutral-500 text-sm">
        or with an email link
      </p>
    </div>
  );
}
