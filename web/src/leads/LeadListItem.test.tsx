import { cleanup, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LeadItem } from "../api/types/LeadItem";
import { LeadListItem } from "./LeadListItem";

const ADA: LeadItem = {
  id: "6f1d1c3e-2d1e-4a5b-9d1a-0c2b5a7d9e10",
  name: "Ada Lovelace",
  phone: "+6591234567",
  source: "web_form",
  campaign: null,
  status: "new",
  created_at: "2026-12-21T00:00:00Z",
};

function show(lead: LeadItem) {
  return render(
    <MemoryRouter>
      <ul>
        <LeadListItem lead={lead} />
      </ul>
    </MemoryRouter>,
  );
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-12-21T00:10:00Z"));
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("LeadListItem", () => {
  it("is one card to the lead's page: who, how to reach them, how long since, and where they are", () => {
    show(ADA);

    const card = screen.getByRole("link", { name: /ada lovelace/i });
    expect(card.getAttribute("href")).toBe(`/leads/${ADA.id}`);
    // As one line of text, top to bottom: nothing else is on the card.
    expect(card.textContent).toBe(
      "Ada Lovelace10 min ago+6591234567NewWeb form",
    );
    // Its status and its source; no campaign came with it, so no tag for one.
    expect(card.lastElementChild?.children).toHaveLength(2);
  });

  it("tags the lead with the source's name, and with its campaign when it came from one", () => {
    show({
      ...ADA,
      source: "meta_lead_ad",
      campaign: "Spring sale",
      status: "qualified",
    });

    const card = screen.getByRole("link", { name: /ada lovelace/i });
    expect(within(card).getByText("Qualified")).toBeTruthy();
    expect(within(card).getByText("Meta lead ad")).toBeTruthy();
    expect(within(card).getByText("Spring sale")).toBeTruthy();
  });
});
