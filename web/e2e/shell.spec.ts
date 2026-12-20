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

test("serves a valid web app manifest with 192 and 512 pixel PNG icons", async ({
  request,
}) => {
  const manifestRes = await request.get("/manifest.webmanifest");
  expect(manifestRes.status()).toBe(200);
  const contentType = manifestRes.headers()["content-type"] ?? "";
  expect(contentType).toContain("json");

  const manifest = (await manifestRes.json()) as {
    name: string;
    short_name: string;
    display: string;
    start_url: string;
    icons: Array<{ src: string; sizes: string; type: string }>;
  };

  expect(manifest.name).toBe("leadbuzz");
  expect(manifest.display).toBe("standalone");
  expect(manifest.start_url).toBe("/");

  const expectedSizes = new Map<string, number>([
    ["192x192", 192],
    ["512x512", 512],
  ]);

  for (const [sizeLabel, expectedPixels] of expectedSizes) {
    const icon = manifest.icons.find((entry) => entry.sizes === sizeLabel);
    expect(icon, `manifest must declare a ${sizeLabel} icon`).toBeDefined();
    if (!icon) {
      continue;
    }
    const iconRes = await request.get(icon.src);
    expect(iconRes.status(), `icon ${icon.src} must return 200`).toBe(200);
    const body = await iconRes.body();
    // Verify PNG signature and IHDR width/height (bytes 16..24 big-endian).
    expect(body.subarray(0, 8).toString("hex")).toBe("89504e470d0a1a0a");
    expect(body.readUInt32BE(16)).toBe(expectedPixels);
    expect(body.readUInt32BE(20)).toBe(expectedPixels);
  }
});

test("registers and activates a service worker that controls the page on reload", async ({
  page,
}) => {
  await page.goto("/");

  const scriptUrl = await page.evaluate(async () => {
    const registration = await navigator.serviceWorker.ready;
    const active =
      registration.active ?? registration.waiting ?? registration.installing;
    return active?.scriptURL ?? "";
  });
  expect(scriptUrl).toContain("/sw.js");

  // After activation with clientsClaim(), the page is controlled on the next navigation/reload.
  await page.reload();
  const controlled = await page.evaluate(
    () => navigator.serviceWorker.controller?.scriptURL ?? "",
  );
  expect(controlled).toContain("/sw.js");
});
