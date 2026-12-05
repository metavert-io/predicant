/**
 * What global setup hands the tests: the run wallet (its lane and index, not its
 * key: tests derive the key again from the treasury, in Node) and what it cost.
 * Kept in a file under test-results-live so teardown can sweep even after a crash.
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { Lane } from "./fund";

export interface RunState {
  lane: Lane;
  index: number;
  address: string;
  startedAt: number;
  /** Treasury balance before the run (lamports). */
  treasuryBefore: number;
  /** The treasury's pUSDC reserve before the run (base units, as a string). */
  reserveBefore: string;
  funded: number;
  /** What setup sent out of the treasury and got back (lamports). */
  setupLedger: { out: number; in: number };
  /** The RPC calls setup made, by method. */
  setupRpc?: Record<string, number>;
  commit?: string;
}

const here = dirname(fileURLToPath(import.meta.url));
export const STATE_FILE = join(here, "..", "test-results-live-state", "run.json");

export function saveState(s: RunState): void {
  mkdirSync(dirname(STATE_FILE), { recursive: true });
  writeFileSync(STATE_FILE, JSON.stringify(s, null, 2));
}

export function loadState(): RunState {
  if (!existsSync(STATE_FILE)) throw new Error("No run state: global setup didn't run (use npm run e2e:live).");
  return JSON.parse(readFileSync(STATE_FILE, "utf8")) as RunState;
}
