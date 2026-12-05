import { describe, expect, it } from "vitest";
import { OLDER_GATEWAY } from "../test/health-fixtures";
import { mockHealthDetail, mockHealthHistory } from "./mock";
import { agentsOf, ago, buckets, causeName, count, failuresOf, historySlots, normalize, normalizeEvents, normalizeHistory, sortIssues, stuckOf, sumGroup, tabOf } from "./health";


describe("health page helpers", () => {
  it("says durations and counts plainly", () => {
    expect(ago(42)).toBe("42 s");
    expect(ago(420)).toBe("7 min");
    expect(ago(3 * 3600)).toBe("3.0 h");
    expect(ago(3 * 86_400)).toBe("3 days");
    expect(count(1234)).toBe("1,234");
    expect(count(248_000)).toBe("248k");
    expect(count(2_500_000)).toBe("2.5M");
    expect(count(12_000_000)).toBe("12M");
  });

  it("fills a day of 10-minute buckets, zero where nothing was counted", () => {
    const now = 1_800_000_123;
    const end = now - (now % 600);
    const b = buckets([{ ts: end, credits: 5 }, { ts: end - 600, credits: 3 }, { ts: end - 200 * 600, credits: 9 }], now);
    expect(b).toHaveLength(144);
    expect(b[143]).toEqual({ ts: end, credits: 5 });
    expect(b[142].credits).toBe(3);
    expect(b.reduce((a, p) => a + p.credits, 0)).toBe(8);
  });
});

describe("reading the health report", () => {
  it("takes an older gateway's answer: the newer sections are null, nothing throws", () => {
    const h = normalize(OLDER_GATEWAY);
    expect(h.deadlines).toBeNull();
    expect(h.feed).toBeNull();
    expect(h.money_checks).toBeNull();
    expect(h.deploy).toBeNull();
    expect(h.client_errors).toBeNull();
    expect(h.wallets[0].runway).toBeNull();
    expect(h.processes[1].ops).toBeNull();
    expect(h.markets.missing_readings).toEqual([]);
    expect(h.rpc.plan).toEqual({ name: "Helius Developer", credits_month: 10_000_000 });
  });

  it("takes nothing at all, or the wrong types, without throwing", () => {
    for (const raw of [{}, null, "oops", { issues: "x", rpc: 3, processes: [null, 1], markets: { missing_readings: "no" }, wallets: [{ runway: 5 }] }]) {
      const h = normalize(raw);
      expect(h.issues).toEqual([]);
      expect(h.rpc.series).toEqual([]);
      expect(h.markets.overdue).toEqual([]);
      expect(h.markets.missing_readings).toBeNull();
    }
  });

  it("reads every section of a current answer (the demo's)", () => {
    const h = normalize(mockHealthDetail([], 1_800_000_000));
    expect(h.deadlines?.batches_overdue).toHaveLength(1);
    expect(h.markets.missing_readings?.[0].missing).toEqual([2]);
    expect(h.feed?.live).toBe(true);
    expect(h.money_checks?.failures).toEqual([]);
    expect(h.deploy?.commit).toMatch(/^5db8d0c/);
    expect(h.wallets[1].runway?.days_left).toBe(2.5);
    expect(h.client_errors?.by_error[0]).toEqual({ error: "BatchClosed", count: 3 });
    const keeper = h.processes.find((p) => p.name === "keeper")!.ops;
    expect(sumGroup(keeper, "sent").clear).toBeGreaterThan(0);
    expect(failuresOf(keeper).map((f) => f.cause)).toEqual(["blockhash_not_found", "StatementTooOld"]);
    expect(stuckOf(keeper)[0].streak).toBe(3);
    const swarm = h.processes.find((p) => p.name === "swarm")!.ops;
    expect(agentsOf(swarm)[0]).toMatchObject({ name: "degen-moon", stuck: true });
  });

  it("files each issue under its section, by kind or by an older gateway's area", () => {
    expect(tabOf({ kind: "price_invalid_possible", area: "markets" })).toBe("markets");
    expect(tabOf({ kind: "money_vault_books", area: "money" })).toBe("markets");
    expect(tabOf({ kind: "process_stuck", area: "processes" })).toBe("bots");
    expect(tabOf({ kind: "rpc_plan", area: "rpc" })).toBe("rpc");
    expect(tabOf({ kind: "wallet_runway", area: "wallets" })).toBe("wallets");
    expect(tabOf({ kind: "feed_down", area: "feed" })).toBe("chain");
    expect(tabOf({ kind: "client_errors", area: "web" })).toBe("events");
    expect(tabOf({ area: "batches" })).toBe("markets");
    expect(tabOf({ area: "chain" })).toBe("chain");
    expect(tabOf({ area: "processes" })).toBe("bots");
    const sorted = sortIssues([
      { level: "warning", area: "a", text: "1" },
      { level: "critical", area: "b", text: "2" },
      { level: "warning", area: "c", text: "3" },
    ]);
    expect(sorted.map((i) => i.text)).toEqual(["2", "1", "3"]);
    // Notes (a live-test market, the free fallback refusing calls) come last.
    const withNotes = sortIssues([
      { level: "info", area: "rpc", text: "n" },
      { level: "warning", area: "a", text: "w" },
      { level: "critical", area: "b", text: "c" },
    ]);
    expect(withNotes.map((i) => i.text)).toEqual(["c", "w", "n"]);
  });

  it("keeps notes, the fallback's refusals and test markets apart", () => {
    const h = normalize({
      issues: [
        { level: "info", area: "rpc", kind: "rpc_fallback_limited", text: "The free fallback refused 302 calls." },
        { level: "bogus", area: "rpc", text: "unknown levels are warnings" },
      ],
      rpc: { last_hour: { calls: 10, credits: 10, limited: 0, fallback_limited: 302 } },
      markets: { missing_readings: [{ address: "m", title: "t", close_ts: 1, missing: [0], invalid_from: 2, test_market: true }] },
    });
    expect(h.issues.map((i) => i.level)).toEqual(["info", "warning"]);
    expect(h.rpc.last_hour).toMatchObject({ limited: 0, fallback_limited: 302 });
    expect(h.markets.missing_readings?.[0].test_market).toBe(true);
  });

  it("names causes plainly and keeps the program's error names", () => {
    expect(causeName("blockhash_not_found")).toBe("Blockhash not found");
    expect(causeName("StatementTooOld")).toBe("StatementTooOld");
    expect(causeName("rpc_error_-32002")).toBe("RPC error -32002");
    expect(causeName("something_new")).toBe("Something new");
  });

  it("lays history on a fixed grid, blank where no snapshot was kept", () => {
    const now = 1_800_000_000;
    const hist = normalizeHistory(mockHealthHistory("24h", now));
    expect(hist.hours.length).toBe(24);
    const slots = historySlots(hist.hours, "24h", now);
    expect(slots).toHaveLength(24);
    expect(slots.filter((s) => s.credits == null)).toHaveLength(1); // the current hour has no snapshot yet
    const week = historySlots(normalizeHistory(mockHealthHistory("7d", now)).hours, "7d", now);
    expect(week).toHaveLength(168);
    expect(week.filter((s) => s.credits == null).length).toBe(3); // the restart's two hours and the current one
    const month = historySlots(normalizeHistory(mockHealthHistory("30d", now)).hours, "30d", now);
    expect(month).toHaveLength(30);
    expect(normalizeHistory("<!doctype html>").hours).toEqual([]);
  });

  it("reads events, and nothing from the app's HTML", () => {
    expect(normalizeEvents({ events: [{ ts: 1, kind: "settled", level: "info", msg: "x", market: null, source: "keeper" }, { ts: 2, level: "bogus" }] })).toEqual([
      { ts: 1, kind: "settled", level: "info", msg: "x", market: null, market_title: null, source: "keeper" },
      { ts: 2, kind: "event", level: "info", msg: "", market: null, market_title: null, source: "" },
    ]);
    expect(normalizeEvents("<html>")).toEqual([]);
  });
});
