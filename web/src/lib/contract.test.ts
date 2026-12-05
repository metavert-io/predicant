/**
 * The gateway's JSON against the app's types: each snapshot the gateway's
 * contract tests record (crates/predicant-gateway/snapshots, from a replayed
 * run over a fixed cache) is compiled as an object literal of the type the app
 * reads it as. A missing field, a wrong type, or a value outside a union
 * ("trading" | "settled" | …) fails here; fields the app doesn't read are
 * allowed. After a deliberate change to an endpoint: UPDATE_SNAPSHOTS=1 cargo
 * test -p predicant-gateway contract, then this test.
 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const SNAPSHOTS = resolve(__dirname, "../../../crates/predicant-gateway/snapshots");

/** Each endpoint's snapshot and the type the app reads it as (gateway.ts, badges.ts, Pilot.tsx). */
const CASES: Array<[string, string, string]> = [
  ["markets", "GET /v1/markets", "{ slot: number; markets: MarketView[] }"],
  ["market_price", "GET /v1/markets/{address} (price market)", "MarketDetail"],
  ["market_web", "GET /v1/markets/{address} (web market)", "MarketDetail"],
  ["market_history", "GET /v1/markets/{address}/history", "{ points: HistoryPoint[] }"],
  ["trades", "GET /v1/trades", "TradesPage"],
  ["pnl", "GET /v1/pnl/{owner}", "PnlView"],
  ["totals", "GET /v1/totals", "TotalsView"],
  ["history", "GET /v1/history/{owner}", "WalletHistoryView"],
  ["badges", "GET /v1/badges/{owner}", "BadgesView"],
  ["stats", "GET /v1/stats", "Stats"],
  ["faucet_log", "GET /v1/faucet/log", "FaucetLogRaw"],
];

/** Fields the gateway sends that the app's type doesn't declare: allowed. */
const EXCESS_PROPERTY = new Set([2353, 2561]);

function check(): Map<string, string[]> {
  const here = resolve(__dirname);
  const file = resolve(here, "__gateway_contract__.ts");
  const lines = [
    'import type { HistoryPoint, MarketDetail, MarketView, PnlView, TotalsView, TradesPage, WalletHistoryView } from "./types";',
    'import type { BadgesView } from "./badges";',
    'import type { Stats } from "../pages/Pilot";',
    'import type { FaucetLogRaw } from "./faucetlog";',
  ];
  for (const [name, , type] of CASES) {
    const json = readFileSync(resolve(SNAPSHOTS, `${name}.json`), "utf8").trim();
    lines.push(`export const ${name}: ${type} = ${json};`);
  }
  const source = lines.join("\n");
  // Each case's first line (its JSON spans many).
  const firstLine = new Map<string, number>();
  source.split("\n").forEach((l, i) => {
    const m = /^export const (\w+):/.exec(l);
    if (m) firstLine.set(m[1], i);
  });
  const options: ts.CompilerOptions = {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    jsx: ts.JsxEmit.ReactJSX,
    strict: true,
    skipLibCheck: true,
    noEmit: true,
    resolveJsonModule: true,
    types: ["vite/client", "node"],
    typeRoots: [resolve(here, "../../node_modules/@types")],
  };
  const host = ts.createCompilerHost(options);
  const getSourceFile = host.getSourceFile.bind(host);
  host.getSourceFile = (name, lang, onError, create) => (resolve(name) === file ? ts.createSourceFile(name, source, lang) : getSourceFile(name, lang, onError, create));
  const fileExists = host.fileExists.bind(host);
  host.fileExists = (name) => resolve(name) === file || fileExists(name);
  const readFile = host.readFile.bind(host);
  host.readFile = (name) => (resolve(name) === file ? source : readFile(name));
  const program = ts.createProgram([file], options, host);
  const sf = program.getSourceFile(file)!;
  const out = new Map<string, string[]>();
  const order = [...firstLine.entries()].sort((a, b) => a[1] - b[1]);
  for (const d of [...program.getSyntacticDiagnostics(sf), ...program.getSemanticDiagnostics(sf)]) {
    if (EXCESS_PROPERTY.has(d.code)) continue;
    const { line } = sf.getLineAndCharacterOfPosition(d.start ?? 0);
    const name = order.filter(([, l]) => l <= line).pop()?.[0] ?? "(imports)";
    const text = ts.flattenDiagnosticMessageText(d.messageText, "\n");
    const list = out.get(name) ?? [];
    list.push(`line ${line - (firstLine.get(name) ?? 0) + 1}: ${text} [TS${d.code}]`);
    out.set(name, list);
  }
  return out;
}

describe("gateway JSON against the app's types", () => {
  const problems = check();
  it("compiles the generated file", () => {
    expect(problems.get("(imports)") ?? []).toEqual([]);
  });
  for (const [name, route, type] of CASES) {
    it(`${route} is a ${type}`, () => {
      expect(problems.get(name) ?? []).toEqual([]);
    });
  }
});
