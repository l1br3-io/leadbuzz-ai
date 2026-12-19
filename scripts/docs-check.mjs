#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function collectMarkdownFiles(dir) {
  const results = [];
  if (!fs.existsSync(dir)) return results;
  const entries = fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
    a.name.localeCompare(b.name),
  );
  for (const entry of entries) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectMarkdownFiles(full));
    } else if (entry.isFile() && entry.name.endsWith(".md")) {
      results.push(full);
    }
  }
  return results;
}

function stripCode(markdown) {
  const lines = markdown.split(/\r?\n/);
  const kept = [];
  let inFence = false;
  let fenceChar = "";
  let fenceLen = 0;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const match = line.match(/^\s*(`{3,}|~{3,})/);
    if (match) {
      const marker = match[1];
      if (!inFence) {
        inFence = true;
        fenceChar = marker[0];
        fenceLen = marker.length;
        kept.push("");
        continue;
      }
      if (marker[0] === fenceChar && marker.length >= fenceLen) {
        inFence = false;
        kept.push("");
        continue;
      }
    }
    kept.push(inFence ? "" : line);
  }

  // Strip inline code spans (`...`) while preserving line numbers.
  return kept.map((line) => line.replace(/(`+)[\s\S]*?\1/g, ""));
}

function extractTargets(markdown) {
  const cleaned = stripCode(markdown);
  const targets = [];

  for (let idx = 0; idx < cleaned.length; idx++) {
    const lineNo = idx + 1;
    const line = cleaned[idx];

    // Reference-style link definitions: [label]: target
    const refMatch = line.match(/^\s*\[(?!\^)[^\]]+\]:\s*<?([^\s>]+)>?/);
    if (refMatch) {
      targets.push({ line: lineNo, raw: refMatch[1] });
    }

    // Inline links and images: [text](target "title") or ![alt](target)
    const inlineRe = /!?\[[^\]]*\]\(\s*(?:<([^>]+)>|([^\s)]+))(?:\s+(?:"[^"]*"|'[^']*'|\([^)]*\)))?\s*\)/g;
    for (const m of line.matchAll(inlineRe)) {
      targets.push({ line: lineNo, raw: m[1] ?? m[2] });
    }
  }

  return targets;
}

function isRelativeTarget(raw) {
  if (!raw || raw.startsWith("#") || raw.startsWith("/")) return false;
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) return false;
  return true;
}

const files = [];
const readme = path.join(root, "README.md");
if (fs.existsSync(readme)) files.push(readme);
files.push(...collectMarkdownFiles(path.join(root, "docs")));

const errors = [];

for (const file of files) {
  const relFile = path.relative(root, file);
  const content = fs.readFileSync(file, "utf8");
  for (const { line, raw } of extractTargets(content)) {
    if (!isRelativeTarget(raw)) continue;
    const withoutFragment = raw.split("#")[0].split("?")[0];
    if (!withoutFragment) continue;
    let decoded;
    try {
      decoded = decodeURIComponent(withoutFragment);
    } catch {
      decoded = withoutFragment;
    }
    const targetPath = path.resolve(path.dirname(file), decoded);
    if (!fs.existsSync(targetPath)) {
      errors.push(`${relFile}:${line}: broken link '${raw}'`);
    }
  }
}

if (errors.length > 0) {
  for (const err of errors) {
    console.error(err);
  }
  process.exit(1);
}
