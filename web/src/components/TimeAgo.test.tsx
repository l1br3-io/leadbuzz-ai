import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TimeAgo } from "./TimeAgo";

const NOW = new Date("2026-12-21T12:00:00Z");

/** The moment `minutes` before now, as the API writes a time. */
function ago(minutes: number): string {
  return new Date(NOW.getTime() - minutes * 60_000).toISOString();
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(NOW);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("TimeAgo", () => {
  it("says just now under a minute ago, and for a time ahead of this clock", () => {
    render(
      <p>
        <TimeAgo at={ago(0.5)} /> <TimeAgo at={ago(-5)} />
      </p>,
    );

    expect(screen.getAllByText("just now")).toHaveLength(2);
  });

  it("counts minutes, hours, and days, each rounded down", () => {
    const DAY = 24 * 60;
    const said: Array<[number, string]> = [
      [1, "1 min ago"],
      [59, "59 min ago"],
      [60, "1 h ago"],
      [23 * 60 + 59, "23 h ago"],
      [DAY, "1 d ago"],
      [6 * DAY + 59, "6 d ago"],
    ];

    for (const [minutes, words] of said) {
      const { unmount } = render(<TimeAgo at={ago(minutes)} />);
      expect(screen.getByText(words), `${minutes} minutes`).toBeTruthy();
      unmount();
    }
  });

  it("gives the date once a week has passed", () => {
    const at = ago(30 * 24 * 60);
    render(<TimeAgo at={at} />);

    const date = new Intl.DateTimeFormat(undefined, {
      dateStyle: "medium",
    }).format(new Date(at));
    expect(screen.getByText(date)).toBeTruthy();
  });

  it("is a time element, with the moment as machines read it", () => {
    render(<TimeAgo at="2026-12-21T10:11:12.123456Z" />);

    const time = screen.getByText("1 h ago");
    expect(time.tagName).toBe("TIME");
    expect(time.getAttribute("datetime")).toBe("2026-12-21T10:11:12.123Z");
  });
});
