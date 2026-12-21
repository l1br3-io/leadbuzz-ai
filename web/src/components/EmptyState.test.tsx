import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { EmptyState } from "./EmptyState";

afterEach(cleanup);

describe("EmptyState", () => {
  it("says what is empty as a heading, and what that means under it", () => {
    render(
      <EmptyState title="No leads yet">
        A lead shows up here as soon as one arrives.
      </EmptyState>,
    );

    expect(
      screen.getByRole("heading", { level: 2, name: "No leads yet" }),
    ).toBeTruthy();
    expect(
      screen.getByText("A lead shows up here as soon as one arrives."),
    ).toBeTruthy();
  });
});
