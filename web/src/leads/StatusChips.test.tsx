import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { LeadCounts } from "../api/types/LeadCounts";
import type { Status } from "../api/types/Status";
import { StatusChips } from "./StatusChips";

const COUNTS: LeadCounts = {
  new: 3,
  contacted: 1,
  qualified: 2,
  won: 1,
  lost: 3,
};

function show(status: Status | null, onChoose = () => undefined) {
  return render(
    <StatusChips counts={COUNTS} status={status} onChoose={onChoose} />,
  );
}

/** Whether the chip reads as the one pressed. */
function pressed(name: string): string | null {
  return screen.getByRole("button", { name }).getAttribute("aria-pressed");
}

afterEach(cleanup);

describe("StatusChips", () => {
  it("shows every status with its count, and all of them together", () => {
    show(null);

    for (const chip of [
      "All 10",
      "New 3",
      "Contacted 1",
      "Qualified 2",
      "Won 1",
      "Lost 3",
    ]) {
      expect(screen.getByRole("button", { name: chip }), chip).toBeTruthy();
    }
  });

  it("presses the status the list is filtered to, and All when it is not", () => {
    show("won");
    expect(pressed("Won 1")).toBe("true");
    expect(pressed("All 10")).toBe("false");
    expect(pressed("New 3")).toBe("false");
    cleanup();

    show(null);
    expect(pressed("All 10")).toBe("true");
    expect(pressed("Won 1")).toBe("false");
  });

  it("asks for the status of the chip tapped, and for every status from All", () => {
    const choose = vi.fn();
    show(null, choose);

    fireEvent.click(screen.getByRole("button", { name: "Lost 3" }));
    fireEvent.click(screen.getByRole("button", { name: "All 10" }));

    expect(choose.mock.calls).toEqual([["lost"], [null]]);
  });
});
