import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";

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

/** The sign-in links the log mailer has written so far, oldest first. */
function linksWritten(): string[] {
  if (serverLog === undefined) {
    throw new Error(
      "E2E_SERVER_LOG is not set: `just e2e` runs these specs, and passes the server's log file to them",
    );
  }
  return readFileSync(serverLog, "utf8").match(LINK) ?? [];
}

// Said first, before a test asks for a link nobody could read.
test.beforeEach(() => {
  linksWritten();
});

/** The link written after `written` links: the mail for the link just asked
 * for. The mail is written before the request is answered, so it is there by
 * now; the poll leaves the file time to reach this process. */
async function linkAfter(written: number): Promise<string> {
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
  return link;
}

/** Asks for a link for `email` on the sign-in page, and returns the link the
 * log mailer then wrote. */
async function askForALink(page: Page, email: string): Promise<string> {
  const written = linksWritten().length;
  await page.getByLabel("Email", { exact: true }).fill(email);
  await page.getByRole("button", { name: "Send a sign-in link" }).click();
  await expect(page.getByRole("status")).toContainText("Check your email");
  return linkAfter(written);
}

/** Opens the link as the mail app would, and taps the one control. */
async function followTheLink(page: Page, link: string): Promise<void> {
  await page.goto(link);
  await page.getByRole("button", { name: "Continue" }).click();
}

/** The sign-in page, sent there by `/settings`, with the way back to it. */
const SENT_FROM_SETTINGS = /\/sign-in\?next=%2Fsettings$/;

/** A guest's whole way in: sent from `/settings` to sign in, a link, and back
 * on the page, signed in as `email`. */
async function signInToSettings(page: Page, email: string): Promise<void> {
  await page.goto("/settings");
  await expect(page).toHaveURL(SENT_FROM_SETTINGS);

  await followTheLink(page, await askForALink(page, email));

  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByText("Signed in as")).toContainText(email);
}

test("a guest asks for a link, and lands back on the page they wanted", async ({
  page,
}) => {
  await signInToSettings(page, "ada@example.com");

  await expect(
    page.getByRole("heading", { level: 1, name: "Settings" }),
  ).toBeVisible();
});

test("the session lasts a reload, and ends at sign-out", async ({ page }) => {
  await signInToSettings(page, "grace@example.com");
  await expect(
    page.getByRole("heading", { level: 1, name: "Settings" }),
  ).toBeVisible();

  await page.reload();
  await expect(page).toHaveURL(/\/settings$/);
  await expect(
    page.getByRole("heading", { level: 1, name: "Settings" }),
  ).toBeVisible();
  await expect(page.getByText("Signed in as")).toContainText(
    "grace@example.com",
  );

  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page).toHaveURL(HOME);

  await page.goto("/settings");
  await expect(page).toHaveURL(/\/sign-in\?next=%2Fsettings$/);
  await expect(
    page.getByRole("heading", { level: 1, name: "Sign in" }),
  ).toBeVisible();
});

test("a link asked for with another site's next lands on the home page", async ({
  page,
}) => {
  await page.goto("/sign-in?next=https%3A%2F%2Fevil.example%2F");

  const link = await askForALink(page, "linus@example.com");
  expect(link).not.toContain("next=");

  await followTheLink(page, link);

  await expect(page).toHaveURL(HOME);
  await expect(
    page.getByRole("heading", { level: 1, name: "leadbuzz" }),
  ).toBeVisible();
});
