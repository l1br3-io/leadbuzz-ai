#!/usr/bin/env node
// Generates deterministic 192x192 and 512x512 PNG PWA icons under web/public/icons/.

import { mkdir } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const requireFromWeb = createRequire(resolve(repoRoot, "web/package.json"));
const sharp = requireFromWeb("sharp");
const outDir = resolve(repoRoot, "web/public/icons");

const iconSvg = Buffer.from(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">
  <rect width="512" height="512" rx="96" fill="#111827" />
  <circle cx="256" cy="236" r="108" fill="none" stroke="#ffffff" stroke-width="28" />
  <circle cx="256" cy="236" r="36" fill="#ffffff" />
  <path d="M168 352h176" stroke="#ffffff" stroke-width="28" stroke-linecap="round" />
</svg>
`,
);

await mkdir(outDir, { recursive: true });

for (const size of [192, 512]) {
  const target = resolve(outDir, `icon-${size}.png`);
  await sharp(iconSvg).resize(size, size).png().toFile(target);
}
