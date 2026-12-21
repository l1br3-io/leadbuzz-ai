import { cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GoogleButton } from "./GoogleButton";

const CLIENT_ID = "123456789012-abc.apps.googleusercontent.com";
const CLIENT_SCRIPT = "https://accounts.google.com/gsi/client";

function config(google: string | null): Response {
  return new Response(JSON.stringify({ google }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

function stubConfig(answer: Response | Error) {
  const fetchMock = vi.fn((_path: string) =>
    answer instanceof Error ? Promise.reject(answer) : Promise.resolve(answer),
  );
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

/** Google's script, wherever a test left it. */
function googleScripts(): NodeListOf<HTMLScriptElement> {
  return document.querySelectorAll(`script[src="${CLIENT_SCRIPT}"]`);
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  googleScripts().forEach((script) => {
    script.remove();
  });
});

describe("GoogleButton", () => {
  it("renders Google's button in redirect mode when Google is on", async () => {
    const fetchMock = stubConfig(config(CLIENT_ID));
    const view = render(<GoogleButton />);

    const onload = await waitFor(() => {
      const element = document.getElementById("g_id_onload");
      expect(element).not.toBeNull();
      return element as HTMLElement;
    });

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock.mock.calls[0]?.[0]).toBe("/api/auth/config");
    expect(onload.getAttribute("data-client_id")).toBe(CLIENT_ID);
    expect(onload.getAttribute("data-ux_mode")).toBe("redirect");
    expect(onload.getAttribute("data-login_uri")).toBe(
      `${window.location.origin}/api/auth/google`,
    );
    expect(onload.getAttribute("data-auto_prompt")).toBe("false");
    expect(view.container.querySelector(".g_id_signin")).not.toBeNull();
    expect(googleScripts()).toHaveLength(1);
  });

  it("renders nothing when Google is off", async () => {
    const fetchMock = stubConfig(config(null));
    const view = render(<GoogleButton />);

    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(view.container.innerHTML).toBe("");
    expect(document.getElementById("g_id_onload")).toBeNull();
    expect(googleScripts()).toHaveLength(0);
  });

  it("renders nothing when the answer cannot be had", async () => {
    const fetchMock = stubConfig(new TypeError("Failed to fetch"));
    const view = render(<GoogleButton />);

    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(view.container.innerHTML).toBe("");
    expect(googleScripts()).toHaveLength(0);
  });

  it("takes Google's script away with it", async () => {
    stubConfig(config(CLIENT_ID));
    const view = render(<GoogleButton />);
    await waitFor(() => expect(googleScripts()).toHaveLength(1));

    view.unmount();

    expect(googleScripts()).toHaveLength(0);
  });
});
