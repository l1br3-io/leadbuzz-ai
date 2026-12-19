import { expect, test } from "@playwright/test";

test("loads the PWA shell at / on a phone viewport", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (err) => errors.push(err.message));

  const response = await page.goto("/");
  expect(response?.status()).toBe(200);
  await expect(
    page.getByRole("heading", { level: 1, name: "leadbuzz" }),
  ).toBeVisible();
  expect(errors).toEqual([]);
});

test("deep link to an unknown path renders the not-found view", async ({
  page,
}) => {
  const response = await page.goto("/no-such-route");
  expect(response?.status()).toBe(200);
  await expect(
    page.getByRole("heading", { level: 1, name: "Page not found" }),
  ).toBeVisible();

  await page.getByRole("link", { name: "Back to home" }).click();
  await expect(
    page.getByRole("heading", { level: 1, name: "leadbuzz" }),
  ).toBeVisible();
});
