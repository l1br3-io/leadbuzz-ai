import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";

// A phone's width, 390 px, for this spec alone: the config's project, and the
// Pixel 7 it names at 412 px, stay as they are.
const PHONE = { width: 390, height: 844 };

/** An address set aside for documentation (RFC 5737), so for no one. */
const OWN_ADDRESS = "203.0.113.7";

// The pages of this spec come from an address of their own. The specs run one
// after another from the one address `just e2e`'s server sees, and a seller's
// address may ask for five sign-in links a minute: with this spec's sign-in
// as a sixth, the next spec's is refused. The server takes the address from
// `X-Forwarded-For` when the peer is loopback, as it is there.
test.use({
  viewport: PHONE,
  extraHTTPHeaders: { "x-forwarded-for": OWN_ADDRESS },
});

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

/** A sign-in link as the mail carries it, with the way back when there is a
 * safe one. */
const LINK = /https?:\/\/\S+\/sign-in\?token=[^\s&]+(?:&next=[^\s&]+)?/g;

/** The home page, with nothing after its one slash. */
const HOME = /^https?:\/\/[^/]+\/$/;

/** A form's page: `/f/`, then its slug. */
const FORM = /\/f\/[A-Za-z0-9_-]+$/;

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

/** A seller's whole way in, the step the other specs take too: a link asked
 * for on the sign-in page, read from the log mailer, and followed. With no
 * page to go back to, the seller lands on the home page, which is the inbox.
 * The sign-in makes the seller's row. */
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

test("a submission on the public form becomes the one card in the inbox, tagged Web form", async ({
  page,
}) => {
  await signIn(page, "ida@example.com");

  // The seller reads their form's link on its settings page, and opens it.
  await page.goto("/settings/form");
  const formLink = page.getByRole("link", { name: FORM });
  await expect(formLink).toBeVisible();
  const seller: { name: string } = await (
    await page.request.get("/api/me")
  ).json();
  await formLink.tap();

  await expect(page).toHaveURL(FORM);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(seller.name);

  // A lead fills the form in, and sends it: the page says thanks.
  const sent = page.waitForRequest(
    (request) =>
      request.method() === "POST" && request.url().endsWith("/leads"),
  );
  await page.getByLabel("Name", { exact: true }).fill("Grace Hopper");
  await page.getByLabel("Phone number", { exact: true }).fill("+65 9123 4567");
  await page
    .getByLabel("Message (optional)", { exact: true })
    .fill("Is the workshop still open?");
  await page.getByRole("button", { name: "Send" }).tap();

  const submission = await sent;
  const body = submission.postDataJSON() as {
    submission_id: string;
    company: string;
  };
  expect(body.submission_id).toMatch(UUID);
  expect(body.company).toBe("");
  await expect(page.getByRole("status")).toContainText("Thank you.");

  // The same submission, sent again from the same page as a double tap or a
  // retry would send it. The server answers the same 202, since it never
  // says whether a number is already in the inbox.
  const again = await page.evaluate(
    async ({ url, body }) => {
      const answer = await fetch(url, {
        method: "POST",
        credentials: "same-origin",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      });
      return answer.status;
    },
    { url: submission.url(), body },
  );
  expect(again).toBe(202);

  // The seller's inbox: the one card, from the web form.
  await page.goto("/");
  const cards = page
    .getByRole("region", { name: "Inbox" })
    .getByRole("listitem");
  await expect(cards).toHaveCount(1);
  await expect(cards).toContainText("Grace Hopper");
  await expect(cards).toContainText("+6591234567");
  await expect(cards.getByText("Web form", { exact: true })).toBeVisible();
});
