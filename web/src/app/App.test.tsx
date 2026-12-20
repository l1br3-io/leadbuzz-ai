import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { App } from "./App";

afterEach(() => {
  cleanup();
  window.history.replaceState({}, "", "/");
});

describe("App", () => {
  it("renders the home shell at /", () => {
    window.history.replaceState({}, "", "/");
    render(<App />);

    expect(
      screen.getByRole("heading", { level: 1, name: /leadbuzz/i }),
    ).toBeTruthy();
  });

  it("renders the not-found view on an unknown path", () => {
    window.history.replaceState({}, "", "/no-such-page");
    render(<App />);

    expect(
      screen.getByRole("heading", { level: 1, name: /not found/i }),
    ).toBeTruthy();
    expect(screen.getByRole("link", { name: /home/i })).toBeTruthy();
  });
});
