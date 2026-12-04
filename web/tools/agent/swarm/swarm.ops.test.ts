/**
 * What the swarm reports when an agent's orders keep failing: the failure's
 * cause, the agent's streak, "stuck" from the third failure in a row, and the
 * events written for the gateway's log. The chain and the gateway are fakes;
 * an order fails or goes through as the test says.
 */
import { PublicKey } from "@solana/web3.js";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import type { MarketView } from "../../../src/lib/types";
import { opsJson, startWriter } from "./health";
import type { ChainIO } from "./io";
import type { McpClient } from "./mcp";
import { PERSONAS } from "./personas";
import type { Decision } from "./strategy";
import { Swarm } from "./swarm";

const outcome = vi.hoisted(() => ({ error: "That needs 34.52 USDC but only 34.51 USDC of the budget is left." as string | null }));
vi.mock("./orders", () => ({
  placeOrder: async () => {
    if (outcome.error) throw new Error(outcome.error);
    return { signature: "sig", simulated: false, shares: 1_000_000n, maxSpend: 600_000n, pricePerShare: 0.6, batchId: 0 };
  },
}));

const SEED = "ops-test-seed-not-a-secret-0123456789";
const MINT = new PublicKey("RD11Y2tTsRaHSFDNbqBHJtrnvWNpe5JdzsNdJ6E7Ujo");
const T0 = Date.parse("2026-12-04T00:00:00Z");
const MARKET = { address: "Mkt111", title: "a market", status: "trading", price_yes: 0.5 } as unknown as MarketView;

const io = {
  chain: {} as ChainIO["chain"],
  genesisHash: async () => "devnet",
  slot: async () => 1_000_000n,
  slotSeconds: async () => 0.4,
  swig: async () => null,
  lamports: async () => 0n,
  tokens: async () => 0n,
  many: async (keys: PublicKey[]) => keys.map(() => null),
  submit: async () => ({ signature: "sent", simulated: false }),
  airdrop: async () => "airdrop",
} as ChainIO;
const mcp: McpClient = {
  async call<T>(): Promise<T> {
    throw new Error("not used");
  },
};

describe("a stuck agent shows on the health page", () => {
  it("counts the cause, flags the agent after three identical failures, writes events, and clears it after an order", async () => {
    const dir = mkdtempSync(join(tmpdir(), "swarm-ops-"));
    try {
      startWriter("swarm", dir);
      const clock = { t: T0 };
      const swarm = await Swarm.create({ seed: SEED, personas: PERSONAS.slice(0, 1), io, mcp, gatewayUrl: "http://gateway.invalid", mint: MINT, now: () => clock.t, log: () => {} });
      const name = PERSONAS[0].name;
      const buy: Decision = { kind: "buy", side: "yes", budget: 34.52, opinion: 0.6, reason: "test" };
      const order = () => (swarm as unknown as { execute(a: unknown, m: MarketView, d: Decision): Promise<unknown> }).execute(swarm.agents[0], MARKET, buy);
      for (let i = 0; i < 3; i++) {
        clock.t += 30_000;
        expect(await order()).toBeNull();
      }
      let ops = opsJson(Math.floor(clock.t / 1000));
      expect(ops.failures.mandate_budget).toMatchObject({ hour: 3, action: "order", market: "Mkt111" });
      expect(ops.agents[name]).toMatchObject({ stuck: true, streak: 3, since: Math.floor((T0 + 30_000) / 1000) });
      expect(ops.stuck.find((s) => s.key === name)).toMatchObject({ cause: "mandate_budget", streak: 3 });
      const events = readFileSync(join(dir, "swarm.events.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));
      // One send_failed (the repeats are held back) and one agent_stuck.
      expect(events.map((e) => e.kind)).toEqual(["send_failed", "agent_stuck"]);
      expect(events[1]).toMatchObject({ level: "error", market: "Mkt111", data: { agent: name, cause: "mandate_budget", streak: 3 } });

      // The next order goes through: the streak ends and the agent is no longer stuck.
      outcome.error = null;
      clock.t += 30_000;
      expect(await order()).not.toBeNull();
      ops = opsJson(Math.floor(clock.t / 1000));
      expect(ops.agents[name]).toMatchObject({ stuck: false, streak: 0, last_trade_ts: Math.floor(clock.t / 1000) });
      expect(ops.last_ok.order).toBe(Math.floor(clock.t / 1000));
      expect(readFileSync(join(dir, "swarm.events.jsonl"), "utf8")).toContain('"kind":"agent_recovered"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
