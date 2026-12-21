import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Tag } from "./Tag";

afterEach(cleanup);

describe("Tag", () => {
  it("shows its text as one short label", () => {
    render(
      <p>
        from <Tag>Web form</Tag>
      </p>,
    );

    expect(screen.getByText("Web form").tagName).toBe("SPAN");
  });
});
