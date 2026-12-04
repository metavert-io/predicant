/**
 * summary.md for a run: per wallet, the extension version, each flow's result, the wallet's
 * warnings, what the wallet changed in our transactions, the app's error reports and the
 * sweep. Reads <out>/<wallet>-summary.json and <out>/report.json.
 *
 *   npx tsx e2e-wallets/summarize.ts <out> [exit code]   writes <out>/summary.md, prints it
 */
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { DecodedIx } from "./capture";

interface Summary {
  wallet: string;
  extension: { id: string; version: string };
  site: string;
  address: string;
  steps: Array<{ step: string; result: string; note?: string; signature?: string }>;
  warnings: Array<{ request: string; text: string; screenshot?: string }>;
  telemetry: Array<{ step: string; body: unknown }>;
  pageErrors: Array<{ step: string; text: string }>;
  walletTx?: Array<{ step: string; diff: Array<{ added: DecodedIx[]; removed: DecodedIx[]; changed: Array<{ before: DecodedIx; after: DecodedIx }> } | null> }>;
  sends?: Array<{ step: string; via: string; status: number | null; answer: string }>;
  sweptLamports: number | string;
}

export function summarize(out: string, code: number | null): string {
  const lines: string[] = [];
  const files = existsSync(out) ? readdirSync(out).filter((f) => f.endsWith("-summary.json")) : [];
  let failed = code !== null && code !== 0;
  lines.push(`# Wallet smoke tests: ${new Date().toISOString().replace("T", " ").slice(0, 16)} UTC`, "");
  if (!files.length) {
    lines.push("No wallet ran (setup failed before any project started). See run.log.");
    failed = true;
  }
  for (const f of files.sort()) {
    const s = JSON.parse(readFileSync(join(out, f), "utf8")) as Summary;
    const bad = s.steps.filter((x) => x.result === "failed");
    if (bad.length || s.steps.length === 0) failed = true;
    lines.push(`## ${s.wallet} ${s.extension.version}: ${bad.length ? "FAILED" : s.steps.length ? "passed" : "did not run"}`, "");
    for (const x of s.steps) lines.push(`- ${x.step}: ${x.result}${x.note ? ` (${x.note})` : ""}${x.signature ? ` [tx](https://explorer.solana.com/tx/${x.signature}?cluster=devnet)` : ""}`);
    if (s.warnings.length) {
      lines.push("", "Wallet warnings:");
      for (const w of s.warnings) lines.push(`- ${w.request}: "${w.text}"`);
    }
    const changes = (s.walletTx ?? []).flatMap((t) =>
      t.diff.flatMap((d) =>
        d
          ? [
              ...d.added.map((i) => `${t.step}: added ${i.what}${i.what.startsWith("Set") ? "" : ` (${i.program})`}`),
              ...d.removed.map((i) => `${t.step}: removed ${i.what}`),
              ...d.changed.map((c) => `${t.step}: changed ${c.before.what} → ${c.after.what}`),
            ]
          : [],
      ),
    );
    if (changes.length) {
      lines.push("", "What the wallet changed before signing:");
      for (const c of changes) lines.push(`- ${c}`);
    }
    const sendErrors = (s.sends ?? []).filter((x) => x.status !== 200 || /"error"/.test(x.answer));
    if (sendErrors.length) {
      lines.push("", "Sends that failed:");
      for (const x of sendErrors) lines.push(`- ${x.step} via ${x.via}: HTTP ${x.status} ${x.answer.slice(0, 300)}`);
    }
    if (s.telemetry.length) {
      failed = true;
      lines.push("", "Browser error reports the app tried to send:");
      for (const t of s.telemetry) lines.push(`- ${t.step}: ${JSON.stringify(t.body)}`);
    }
    if (s.pageErrors.length) {
      lines.push("", "Uncaught page errors:");
      for (const e of s.pageErrors) lines.push(`- ${e.step}: ${e.text}`);
    }
    lines.push("", `Swept back to the treasury: ${typeof s.sweptLamports === "number" ? `${(s.sweptLamports / 1e9).toFixed(4)} SOL` : s.sweptLamports}`, "");
  }
  lines.push(failed ? "RESULT: FAILED" : "RESULT: passed", "");
  const text = lines.join("\n");
  writeFileSync(join(out, "summary.md"), text);
  return text;
}

if (process.argv[1]?.endsWith("summarize.ts")) {
  const [out, code] = process.argv.slice(2);
  if (!out) throw new Error("usage: summarize.ts <out> [exit code]");
  const text = summarize(out, code === undefined ? null : Number(code));
  console.log(text);
  process.exit(/RESULT: FAILED/.test(text) ? 1 : 0);
}
