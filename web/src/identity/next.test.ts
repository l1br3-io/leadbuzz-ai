import { describe, expect, it } from "vitest";
import { safeNext } from "./next";

describe("safeNext", () => {
  it("keeps a path on this origin", () => {
    expect(safeNext("/settings")).toBe("/settings");
    expect(safeNext("/leads?page=2")).toBe("/leads?page=2");
    expect(safeNext(`/${"a".repeat(199)}`)).toHaveLength(200);
  });

  it("drops anything that could leave the origin", () => {
    for (const unsafe of [
      "https://evil.example/",
      "//evil.example/",
      "/\\evil.example/",
      " /settings",
      "settings",
      "",
      `/${"a".repeat(200)}`,
    ]) {
      expect(safeNext(unsafe), JSON.stringify(unsafe)).toBeNull();
    }
  });

  it("drops nothing at all", () => {
    expect(safeNext(null)).toBeNull();
    expect(safeNext(undefined)).toBeNull();
  });
});
