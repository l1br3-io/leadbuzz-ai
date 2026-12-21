import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";

// A phone's width, 390 px, for this spec alone: the config's project, and the
// Pixel 7 it names at 412 px, stay as they are.
const PHONE = { width: 390, height: 844 };

test.use({ viewport: PHONE });

// Said of the page each test opens, so that the width is one the page was
// seen at, not only one this file asked for.
test.beforeEach(({ page }) => {
  expect(page.viewportSize()).toEqual(PHONE);
});

/**
 * The server's log file, which `just e2e` hands over. There the mailer writes
 * each sign-in mail in place of sending it, so a test reads the link it asked
 * for the way a seller reads it from their mail.
 */
const serverLog = process.env.E2E_SERVER_LOG;

/**
 * The scratch database's URL, which `just e2e` hands over too. The server
 * runs on that database, and the recipe drops it when the run ends.
 */
const databaseUrl = process.env.E2E_DATABASE_URL;

/** A sign-in link as the mail carries it, with the way back when there is a
 * safe one. */
const LINK = /https?:\/\/\S+\/sign-in\?token=[^\s&]+(?:&next=[^\s&]+)?/g;

/** The home page, with nothing after its one slash. */
const HOME = /^https?:\/\/[^/]+\/$/;

/** An id as the database gives one: a UUID in lowercase. */
const UUID = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/;

/** The sign-in links the log mailer has written so far, oldest first. */
function linksWritten(): string[] {
  if (serverLog === undefined) {
    throw new Error(
      "E2E_SERVER_LOG is not set: `just e2e` runs these specs, and passes the server's log file to them",
    );
  }
  return readFileSync(serverLog, "utf8").match(LINK) ?? [];
}

/** A seller's whole way in, the step `sign-in.spec.ts` takes too: a link
 * asked for on the sign-in page, read from the log mailer, and followed. With
 * no page to go back to, the seller lands on the home page, which is the
 * inbox. The sign-in makes the seller's row, which the seeding then needs. */
async function signIn(page: Page, email: string): Promise<void> {
  await page.goto("/sign-in");
  const written = linksWritten().length;
  await page.getByLabel("Email", { exact: true }).fill(email);
  await page.getByRole("button", { name: "Send a sign-in link" }).click();
  await expect(page.getByRole("status")).toContainText("Check your email");
  // The mail is written before the request is answered, so it is there by
  // now; the poll leaves the file time to reach this process.
  await expect
    .poll(() => linksWritten().length, {
      message: "the log mailer writes the mail that was asked for",
    })
    .toBe(written + 1);
  const link = linksWritten()[written];
  if (link === undefined) {
    throw new Error(
      `the log holds ${written} links, where ${written + 1} were counted`,
    );
  }
  // Opens the link as the mail app would, and taps the one control.
  await page.goto(link);
  await page.getByRole("button", { name: "Continue" }).click();

  await expect(page).toHaveURL(HOME);
  await expect(page.getByText("Signed in as")).toContainText(email);
}

/** Has psql run `statements` on the scratch database, as the recipe has it
 * create and drop the database, and returns what it printed. It stops at the
 * first statement the database refuses. */
function sql(statements: string): string {
  if (databaseUrl === undefined) {
    throw new Error(
      "E2E_DATABASE_URL is not set: `just e2e` runs these specs, and passes the scratch database's URL to them",
    );
  }
  return execFileSync(
    "psql",
    [databaseUrl, "-X", "-v", "ON_ERROR_STOP=1", "-tA", "-c", statements],
    { encoding: "utf8" },
  );
}

/** The id of the seller signed in as `email`, from the row the sign-in made.
 * It is read before it is written into a statement, and taken only as an id. */
function sellerSignedInAs(email: string): string {
  const id = sql(`SELECT id FROM sellers WHERE email = '${email}'`).trim();
  if (!UUID.test(id)) {
    throw new Error(`no seller is signed in as ${email} on this database`);
  }
  return id;
}

/** One lead as a test seeds it: what a card says on the inbox. */
type Seed = {
  name: string;
  phone: string;
  source: "web_form" | "meta_lead_ad";
  campaign: string | null;
  status: "new" | "contacted" | "qualified" | "won" | "lost";
  /** How many minutes ago the lead came. */
  minutesAgo: number;
};

/** Puts `seeds` on the scratch database as the seller's leads, oldest first,
 * and returns their ids in that order. Nothing in the app makes a lead until
 * `web-forms` ships, so the rows are made as `leads::ingest` makes them, with
 * one status event for a lead that is past New. Only constants go into the
 * statements besides ids, each read from the database or made here. */
function seedLeads(seller: string, seeds: Seed[]): string[] {
  const seeded = seeds.map((seed) => ({ id: randomUUID(), seed }));

  // When the lead came, and when it was last changed: for one past New, a
  // minute after it came.
  const ago = (minutes: number) => `now() - interval '${minutes} minutes'`;
  const came = (seed: Seed) => ago(seed.minutesAgo);
  const changed = (seed: Seed) =>
    ago(seed.status === "new" ? seed.minutesAgo : seed.minutesAgo - 1);

  sql(`INSERT INTO leads (id, seller_id, name, phone, source, campaign, status, created_at, updated_at)
       VALUES ${seeded
         .map(
           ({ id, seed }) =>
             `('${id}', '${seller}', '${seed.name}', '${seed.phone}', '${seed.source}', ${
               seed.campaign === null ? "NULL" : `'${seed.campaign}'`
             }, '${seed.status}', ${came(seed)}, ${changed(seed)})`,
         )
         .join(", ")}`);

  // What got a lead past New: one change, from New.
  const pastNew = seeded.filter(({ seed }) => seed.status !== "new");
  if (pastNew.length > 0) {
    sql(`INSERT INTO lead_status_events (id, lead_id, from_status, to_status, changed_at)
         VALUES ${pastNew
           .map(
             ({ id, seed }) =>
               `('${randomUUID()}', '${id}', 'new', '${seed.status}', ${ago(
                 seed.minutesAgo - 1,
               )})`,
           )
           .join(", ")}`);
  }

  return seeded.map(({ id }) => id);
}

test("the inbox lists the seeded leads with their tags, and a chip filters them", async ({
  page,
}) => {
  await signIn(page, "ada@example.com");
  // After the sign-in, which made the seller the leads go under.
  seedLeads(sellerSignedInAs("ada@example.com"), [
    {
      name: "Edsger Dijkstra",
      phone: "+6581230001",
      source: "meta_lead_ad",
      campaign: "Open house",
      status: "qualified",
      minutesAgo: 3,
    },
    {
      name: "Alan Turing",
      phone: "+6581230002",
      source: "meta_lead_ad",
      campaign: "Spring sale",
      status: "new",
      minutesAgo: 2,
    },
    {
      name: "Grace Hopper",
      phone: "+6581230003",
      source: "web_form",
      campaign: null,
      status: "new",
      minutesAgo: 1,
    },
  ]);

  await page.goto("/");
  const inbox = page.getByRole("region", { name: "Inbox" });
  const cards = inbox.getByRole("listitem");

  // Newest first, each card saying who, how to reach them, where they are,
  // and where they came from.
  await expect(cards).toHaveCount(3);
  await expect(cards.nth(0)).toContainText("Grace Hopper");
  await expect(cards.nth(0)).toContainText("+6581230003");
  await expect(cards.nth(0).getByText("New", { exact: true })).toBeVisible();
  await expect(
    cards.nth(0).getByText("Web form", { exact: true }),
  ).toBeVisible();
  await expect(cards.nth(1)).toContainText("Alan Turing");
  await expect(
    cards.nth(1).getByText("Meta lead ad", { exact: true }),
  ).toBeVisible();
  await expect(
    cards.nth(1).getByText("Spring sale", { exact: true }),
  ).toBeVisible();
  await expect(cards.nth(2)).toContainText("Edsger Dijkstra");
  await expect(
    cards.nth(2).getByText("Qualified", { exact: true }),
  ).toBeVisible();
  await expect(
    cards.nth(2).getByText("Open house", { exact: true }),
  ).toBeVisible();

  // Each chip says how many of the seller's leads are in it.
  const chip = (name: string) =>
    inbox.getByRole("button", { name, exact: true });
  await expect(chip("All 3")).toHaveAttribute("aria-pressed", "true");
  await expect(chip("New 2")).toHaveAttribute("aria-pressed", "false");
  await expect(chip("Contacted 0")).toBeVisible();
  await expect(chip("Qualified 1")).toBeVisible();
  await expect(chip("Won 0")).toBeVisible();
  await expect(chip("Lost 0")).toBeVisible();

  await chip("New 2").tap();

  await expect(chip("New 2")).toHaveAttribute("aria-pressed", "true");
  await expect(chip("All 3")).toHaveAttribute("aria-pressed", "false");
  await expect(cards).toHaveCount(2);
  await expect(cards.nth(0)).toContainText("Grace Hopper");
  await expect(cards.nth(1)).toContainText("Alan Turing");
  // The counts are the whole inbox's, whatever the list is filtered to.
  await expect(chip("All 3")).toBeVisible();
  await expect(chip("Qualified 1")).toBeVisible();
});

test("tapping a card opens it, and a status change and a note are still there after a reload", async ({
  page,
}) => {
  await signIn(page, "grace@example.com");
  const lead = seedLeads(sellerSignedInAs("grace@example.com"), [
    {
      name: "Ada Lovelace",
      phone: "+6591234567",
      source: "meta_lead_ad",
      campaign: "Spring sale",
      status: "new",
      minutesAgo: 5,
    },
  ])[0];
  if (lead === undefined) {
    throw new Error("one lead was seeded, so one id came back");
  }

  await page.goto("/");
  await page.getByRole("link", { name: /ada lovelace/i }).tap();
  await expect(page).toHaveURL(new RegExp(`/leads/${lead}$`));
  await expect(
    page.getByRole("heading", { level: 1, name: "Ada Lovelace" }),
  ).toBeVisible();

  const chip = (name: string) =>
    page.getByRole("button", { name, exact: true });
  await chip("Contacted").tap();
  await expect(chip("Contacted")).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText("Moved from New to Contacted")).toBeVisible();

  await page
    .getByLabel("Note", { exact: true })
    .fill("Called back, left a voicemail.");
  await page.getByRole("button", { name: "Add note" }).tap();
  await expect(page.getByText("Called back, left a voicemail.")).toBeVisible();

  // The card is read again, from the server, where both were sent.
  await page.reload();
  await expect(
    page.getByRole("heading", { level: 1, name: "Ada Lovelace" }),
  ).toBeVisible();
  await expect(chip("Contacted")).toHaveAttribute("aria-pressed", "true");
  await expect(chip("New")).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByText("Moved from New to Contacted")).toBeVisible();
  await expect(page.getByText("Called back, left a voicemail.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Edit" })).toBeVisible();
});
