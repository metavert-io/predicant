#!/usr/bin/env node
// Line coverage against the committed floor (coverage-floor.json): fails when
// any crate, or the web app, drops below its floor; --raise moves each floor up
// to one point under what's measured now (floors never go down by themselves).
//
//   cargo llvm-cov --workspace --json --summary-only --output-path target/coverage/rust.json
//   (cd web && npx vitest run --coverage.enabled --coverage.provider=v8 \
//     --coverage.reporter=json-summary --coverage.reportsDirectory=coverage \
//     --coverage.include='src/**/*.{ts,tsx}' --coverage.exclude='src/**/*.test.ts')
//   node scripts/coverage.mjs [--raise] [--rust FILE] [--web FILE]
//
// Rust coverage counts native test runs only: the program's code run inside
// LiteSVM (as compiled BPF) isn't instrumented, so the program crates' numbers
// come from their unit tests.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const flag = (name, dflt) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : dflt;
};
const raise = args.includes("--raise");
const floorFile = join(root, "coverage-floor.json");
const rustFile = resolve(flag("--rust", join(root, "target/coverage/rust.json")));
const webFile = resolve(flag("--web", join(root, "web/coverage/coverage-summary.json")));

/** Lines covered per crate (programs/<name>, crates/<name>), from cargo llvm-cov's JSON export. */
function rustCoverage(file) {
  const data = JSON.parse(readFileSync(file, "utf8"));
  const sums = {};
  for (const f of data.data.flatMap((d) => d.files)) {
    const m = relative(root, f.filename).match(/^(programs|crates)\/([^/]+)\//);
    if (!m) continue;
    const s = (sums[m[2]] ??= { count: 0, covered: 0 });
    s.count += f.summary.lines.count;
    s.covered += f.summary.lines.covered;
  }
  return Object.fromEntries(Object.entries(sums).map(([k, s]) => [k, s.count ? (100 * s.covered) / s.count : 0]));
}

/** The web app's line coverage, from vitest's json-summary. */
function webCoverage(file) {
  return JSON.parse(readFileSync(file, "utf8")).total.lines.pct;
}

const now = {};
const missing = [];
if (existsSync(rustFile)) for (const [k, v] of Object.entries(rustCoverage(rustFile))) now[k] = v;
else missing.push(`Rust report ${relative(root, rustFile)}`);
if (existsSync(webFile)) now.web = webCoverage(webFile);
else missing.push(`web report ${relative(root, webFile)}`);
if (missing.length) {
  console.error(`coverage: missing ${missing.join(" and ")} (see the commands at the top of scripts/coverage.mjs)`);
  process.exit(2);
}

const floors = existsSync(floorFile) ? JSON.parse(readFileSync(floorFile, "utf8")) : { lines: {} };
const one = (x) => Math.floor(x * 10) / 10;
const rows = [];
let failed = false;
for (const area of [...new Set([...Object.keys(floors.lines), ...Object.keys(now)])].sort()) {
  const floor = floors.lines[area];
  const pct = now[area];
  let verdict = "ok";
  if (pct === undefined) {
    verdict = "NOT MEASURED";
    failed = true;
  } else if (floor !== undefined && pct < floor) {
    verdict = "BELOW FLOOR";
    failed = true;
  } else if (floor === undefined) {
    verdict = "new (no floor yet)";
  }
  rows.push([area, floor === undefined ? "-" : floor.toFixed(1), pct === undefined ? "-" : pct.toFixed(2), verdict]);
  if (raise && pct !== undefined) {
    const next = Math.max(0, one(pct - 1));
    if (floor === undefined || next > floor) floors.lines[area] = next;
  }
}

const w = [0, 1, 2, 3].map((i) => Math.max(...[["area", "floor %", "now %", ""], ...rows].map((r) => r[i].length)));
for (const r of [["area", "floor %", "now %", ""], ...rows]) console.log(r.map((c, i) => (i === 0 || i === 3 ? c.padEnd(w[i]) : c.padStart(w[i]))).join("  "));

if (raise) {
  floors.lines = Object.fromEntries(Object.entries(floors.lines).sort(([a], [b]) => a.localeCompare(b)));
  writeFileSync(floorFile, JSON.stringify(floors, null, 2) + "\n");
  console.log(`\nFloors raised where coverage went up: ${relative(root, floorFile)}. Commit it with the tests that earned it.`);
} else if (failed) {
  console.error("\nLine coverage fell below the floor in coverage-floor.json. Add tests (or, if code was deleted on purpose, lower that floor in the same PR and say why).");
  process.exit(1);
}
