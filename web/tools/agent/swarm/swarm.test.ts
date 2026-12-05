import { p256 } from "@noble/curves/p256";
import { PublicKey } from "@solana/web3.js";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import type { MandateView } from "../../../src/lib/mandate";
import type { MarketView } from "../../../src/lib/types";
import { categorize, FairValues, moneylineProb, priceFair, sportsFair, sportsRule, weatherFair, weatherRule, type HourlyPeriod } from "./fairvalue";
import { DEVNET_GENESIS, devnetRefusal, swarmDisabled } from "./io";
import { addressLines, agentKeys, checkSeed, ownerKey, treasuryKey } from "./keys";
import { MAX_GAP_SECS, MIN_GAP_SECS, nextGap, pickAgent, Schedule } from "./pacing";
import { ARCHETYPES, checkPersonas, Persona, PERSONAS } from "./personas";
import { rngFrom } from "./rng";
import { AgentView, entryDecision, exitDecision, fitBudget, MarketSnap, MIN_ORDER, minBuyBudget, opinion } from "./strategy";
import { BATCH_RENT, mandateDecision, POLICY, RENT_EXEMPT_EMPTY, SETUP_RENT, setupCost, SIGNATURE_FEE } from "./wallets";

const fixture = (name: string) => JSON.parse(readFileSync(new URL(`./fixtures/${name}`, import.meta.url), "utf8"));
const SEED = "test-seed-not-a-secret-0123456789";

// ------------------------------------------------------------------ pacing

describe("pacing", () => {
  it("ticks every 15-30 s (mean 22.5 s) and picks heavy agents far more often than light ones", () => {
    const r = rngFrom("pacing-test");
    const schedules = PERSONAS.map((p) => new Schedule(p, SEED));
    const picks = new Array(PERSONAS.length).fill(0);
    let t = Date.parse("2026-12-01T00:00:00Z");
    let sum = 0;
    let min = Infinity;
    let max = 0;
    const n = 20_000; // about 5 days
    for (let k = 0; k < n; k++) {
      const g = nextGap(r);
      sum += g;
      min = Math.min(min, g);
      max = Math.max(max, g);
      t += g * 1000;
      const i = pickAgent(r, PERSONAS, schedules, t);
      expect(i).toBeGreaterThanOrEqual(0);
      picks[i]++;
    }
    expect(min).toBeGreaterThanOrEqual(MIN_GAP_SECS);
    expect(max).toBeLessThanOrEqual(MAX_GAP_SECS);
    expect(sum / n).toBeGreaterThan(22.3);
    expect(sum / n).toBeLessThan(22.7);
    // ~160 ticks an hour in all: a third of the old 480.
    expect(3600 / (sum / n)).toBeGreaterThan(155);
    expect(3600 / (sum / n)).toBeLessThan(165);
    const days = (sum / 86_400);
    const perDay = (filter: (p: Persona) => boolean) => {
      const idx = PERSONAS.map((p, i) => (filter(p) ? i : -1)).filter((i) => i >= 0);
      return idx.reduce((s, i) => s + picks[i], 0) / idx.length / days;
    };
    const heavy = perDay((p) => p.activity === 1);
    const light = perDay((p) => p.activity < 0.1);
    expect(heavy).toBeGreaterThan(5 * light);
    // Light agents: a few times a day; heavy ones: a couple of hundred.
    expect(light).toBeGreaterThan(1);
    expect(light).toBeLessThan(20);
    expect(heavy).toBeGreaterThan(150);
    expect(heavy).toBeLessThan(400);
    // Everyone gets picked at some point.
    expect(picks.every((x) => x > 0)).toBe(true);
  });

  it("heavy agents trade about every minute or two inside a session", () => {
    const r = rngFrom("session-test");
    const schedules = PERSONAS.map((p) => new Schedule(p, SEED));
    const i = PERSONAS.findIndex((p) => p.activity === 1);
    let t = Date.parse("2026-12-01T00:00:00Z");
    let inSession = 0;
    let picked = 0;
    for (let k = 0; k < 40_000; k++) {
      const g = nextGap(r) * 1000;
      t += g;
      if (schedules[i].awake(t)) {
        inSession += g;
        if (pickAgent(r, PERSONAS, schedules, t) === i) picked++;
      } else pickAgent(r, PERSONAS, schedules, t);
    }
    const minutesBetween = inSession / 60_000 / picked;
    expect(minutesBetween).toBeGreaterThan(0.7);
    expect(minutesBetween).toBeLessThan(4);
  });

  it("sessions are the same on every restart and sit inside the agent's active hours", () => {
    const p = PERSONAS[0];
    const a = new Schedule(p, SEED).sessions(20_000);
    const b = new Schedule(p, SEED).sessions(20_000);
    expect(a).toEqual(b);
    for (const [start, end] of a) {
      const localHour = (((start / 3_600_000 + p.utcOffset) % 24) + 24) % 24;
      expect(localHour).toBeGreaterThanOrEqual(p.activeHours[0]);
      expect(localHour).toBeLessThanOrEqual(p.activeHours[1]);
      expect((end - start) / 60_000).toBeGreaterThanOrEqual(p.sessionMinutes[0]);
      expect((end - start) / 60_000).toBeLessThanOrEqual(p.sessionMinutes[1]);
    }
  });
});

// ------------------------------------------------------------------ funding

describe("funding policy", () => {
  it("an agent key holds three busy days of fees, not weeks", () => {
    // The busiest agent over a simulated week, counting every pick as an order (an upper bound).
    const r = rngFrom("funding-test");
    const schedules = PERSONAS.map((p) => new Schedule(p, SEED));
    const picks = new Array(PERSONAS.length).fill(0);
    let t = Date.parse("2026-12-01T00:00:00Z");
    const start = t;
    while (t < start + 7 * 86_400_000) {
      t += nextGap(r) * 1000;
      picks[pickAgent(r, PERSONAS, schedules, t)]++;
    }
    const busiestPerDay = Math.max(...picks) / 7;
    // Owner chores the key pays for (merges, redeems, renewals, extensions): 20 a day at two signatures is generous.
    const chores = 20n * 2n * SIGNATURE_FEE;
    const threeDays = 3n * (BigInt(Math.ceil(busiestPerDay)) * SIGNATURE_FEE + chores);
    expect(POLICY.agentSolTarget).toBeGreaterThanOrEqual(RENT_EXEMPT_EMPTY + threeDays);
    // ...with a margin, but not much more: under five such days.
    expect(POLICY.agentSolTarget).toBeLessThan(RENT_EXEMPT_EMPTY + (5n * threeDays) / 3n);
    // The floor still leaves the key about a day of fees above its rent exemption.
    expect(POLICY.agentSolFloor).toBeGreaterThanOrEqual(RENT_EXEMPT_EMPTY + threeDays / 3n);
  });

  it("a wallet holds one batch's rent, its own rent exemption and a little room", () => {
    expect(POLICY.walletSolFloor).toBeGreaterThan(BATCH_RENT + RENT_EXEMPT_EMPTY);
    expect(POLICY.walletSolTarget).toBeGreaterThan(POLICY.walletSolFloor);
    expect(POLICY.walletSolTarget).toBeLessThan(2n * BATCH_RENT);
    // Surplus is handed back only well above the target (rent that came back after a top-up).
    expect(POLICY.walletReturnAbove).toBeLessThan(BATCH_RENT);
    expect(POLICY.agentReturnAbove).toBeGreaterThan(0n);
  });

  it("setting up an agent costs under 0.03 SOL (it was about 0.114)", () => {
    expect(Number(setupCost()) / 1e9).toBeLessThan(0.03);
    expect(setupCost()).toBe(POLICY.agentSolTarget + POLICY.walletSolTarget + SETUP_RENT);
    // Thirty-four agents: under a SOL in all.
    expect(Number(34n * setupCost()) / 1e9).toBeLessThan(1);
  });
});

// ------------------------------------------------------------------ personas

describe("personas", () => {
  it("has thirty-four agents in the agreed mix, the four scouts last", () => {
    checkPersonas();
    expect(PERSONAS).toHaveLength(34);
    const count = (a: string) => PERSONAS.filter((p) => p.archetype === a).length;
    expect([count("longshot"), count("grinder"), count("value"), count("momentum"), count("contrarian"), count("sports_fan"), count("weather"), count("crypto"), count("casual"), count("scout")]).toEqual([4, 4, 4, 3, 3, 4, 3, 3, 2, 4]);
    // Agent i's keys come from its position: the first thirty keep theirs.
    expect(PERSONAS.slice(30).every((p) => p.archetype === "scout")).toBe(true);
    expect(PERSONAS[29].name).toBe("casual-quin");
    // Scouts in four time zones, so one is usually in a session.
    expect(new Set(PERSONAS.filter((p) => p.archetype === "scout").map((p) => p.utcOffset)).size).toBe(4);
    for (const p of PERSONAS.filter((x) => x.archetype === "value")) {
      expect(p.edge).toBeGreaterThanOrEqual(0.03);
      expect(p.edge).toBeLessThanOrEqual(0.08);
    }
    // ~80% of a sports fan's interest is sports.
    const f = ARCHETYPES.sports_fan.categories;
    expect(f.sports! / Object.values(f).reduce((s, x) => s + x!, 0)).toBeCloseTo(0.8, 1);
  });

  const persona = (name: string, extra: Partial<Persona> = {}) => ({ ...PERSONAS.find((p) => p.name === name)!, noise: 0, ...extra });
  const market = (priceYes: number, category: MarketSnap["category"] = "price"): MarketSnap => ({ address: "M1", title: "test", category, priceYes, orderFee: 0.01 });
  const view = (p: Persona, fair: number | null, extra: Partial<AgentView> = {}): AgentView => ({
    persona: p,
    fair: fair === null ? null : { p: fair, category: "price", basis: "test" },
    move: null,
    cash: 100,
    bankroll: 200,
    exposure: 0,
    ...extra,
  });
  const decide = (v: AgentView, m: MarketSnap) => entryDecision(v, m, opinion(v, m, SEED, rngFrom("x")), rngFrom("y"));

  it("a longshot hunter buys the cheap side, with a small stake", () => {
    const p = persona("longshot-lena");
    const d = decide(view(p, 0.12), market(0.12));
    expect(d.kind).toBe("buy");
    if (d.kind === "buy") {
      expect(d.side).toBe("yes");
      expect(d.budget).toBeLessThan(6);
    }
    const d2 = decide(view(p, 0.9), market(0.9));
    expect(d2.kind === "buy" && d2.side).toBe("no");
    expect(decide(view(p, 0.5), market(0.5)).kind).toBe("pass");
  });

  it("a favourite grinder buys the favourite", () => {
    const p = persona("grinder-hal");
    const d = decide(view(p, 0.82), market(0.82));
    expect(d.kind === "buy" && d.side).toBe("yes");
    const d2 = decide(view(p, 0.2), market(0.2));
    expect(d2.kind === "buy" && d2.side).toBe("no");
    expect(decide(view(p, 0.5), market(0.5)).kind).toBe("pass");
  });

  it("a value trader passes inside its edge and buys outside it", () => {
    const p = persona("value-bram"); // edge 5 points
    expect(decide(view(p, 0.53), market(0.5)).kind).toBe("pass");
    expect(decide(view(p, 0.47), market(0.5)).kind).toBe("pass");
    const d = decide(view(p, 0.62), market(0.5));
    expect(d.kind === "buy" && d.side).toBe("yes");
    const d2 = decide(view(p, 0.38), market(0.5));
    expect(d2.kind === "buy" && d2.side).toBe("no");
    // Kelly sizing: a bigger edge, a bigger stake.
    const big = decide(view(p, 0.75), market(0.5));
    if (d.kind === "buy" && big.kind === "buy") expect(big.budget).toBeGreaterThan(d.budget);
    // Without an estimate, a value trader does nothing.
    expect(decide(view(p, null), market(0.5, "unknown")).kind).toBe("pass");
  });

  it("caps each market at the persona's share of the bankroll and keeps a cash reserve", () => {
    const p = persona("degen-ozzy");
    const d = decide(view(p, 0.9, { bankroll: 100, cash: 100, exposure: 14 }), market(0.5));
    if (d.kind === "buy") expect(d.budget).toBeLessThanOrEqual(1.000001);
    expect(decide(view(p, 0.9, { bankroll: 100, cash: 100, exposure: 15 }), market(0.5)).kind).toBe("pass");
    expect(decide(view(p, 0.9, { cash: 0.6 }), market(0.5)).kind).toBe("pass");
  });

  it("never asks for less than one whole share (the gateway's 'no fill possible at that size')", () => {
    // Live, 2026-12-05: scouts and value traders sent budgets of 0.26-0.6 pUSDC for sides priced
    // around 0.55; the gateway needs about 0.6 there for one share and refused each one.
    expect(minBuyBudget(0.55, 0.01)).toBeGreaterThan(0.59);
    expect(minBuyBudget(0.05, 0.01)).toBeCloseTo(0.01 + MIN_ORDER, 6);
    expect(minBuyBudget(0.95, 0.01)).toBeGreaterThan(1.0);
    const scout = persona("scout-rue");
    for (let k = 0; k < 200; k++) {
      // A small stake (half of it, with no estimate), on a 55% market with room for a share.
      const d = entryDecision(view(scout, null, { cash: 20, bankroll: 20 }), market(0.55, "sports"), 0.56, rngFrom(`small-${k}`));
      if (d.kind === "buy") expect(d.budget).toBeGreaterThanOrEqual(minBuyBudget(0.55, 0.01));
    }
    // A small stake is raised to one share when cash and the per-market cap allow it...
    const v = view(scout, null, { cash: 20, bankroll: 20 });
    expect(fitBudget(0.3, v, market(0.55), 0.55)).toBeCloseTo(minBuyBudget(0.55, 0.01), 5);
    expect(fitBudget(1.5, v, market(0.55), 0.55)).toBeCloseTo(1.5, 5);
    // ...and passed over when they don't: the cap (10% of 5 = 0.5) or the cash after the reserve.
    expect(fitBudget(0.3, view(scout, null, { cash: 20, bankroll: 5 }), market(0.55), 0.55)).toBe(0);
    expect(fitBudget(0.3, view(scout, null, { cash: 1, bankroll: 20 }), market(0.55), 0.55)).toBe(0);
  });

  it("stakes are never round numbers", () => {
    const p = persona("grinder-hal");
    for (let k = 0; k < 200; k++) {
      const d = entryDecision(view(p, 0.85, { cash: 1000, bankroll: 5000 }), market(0.85), 0.85, rngFrom(`stake-${k}`));
      if (d.kind === "buy") expect(Math.round(d.budget * 100) % 25).not.toBe(0);
    }
  });

  it("momentum follows a move and a contrarian fades it", () => {
    const mom = decide(view(persona("momentum-eli"), null, { move: 0.06 }), market(0.4, "unknown"));
    expect(mom.kind === "buy" && mom.side).toBe("yes");
    const con = decide(view(persona("contra-ivo"), 0.4, { move: 0.06 }), market(0.4));
    expect(con.kind === "buy" && con.side).toBe("no");
    expect(decide(view(persona("momentum-eli"), null, { move: 0.01 }), market(0.4, "unknown")).kind).toBe("pass");
  });

  it("a sports fan overrates its team", () => {
    const p = persona("fan-seattle");
    const v = (teams: { yes: string; other: string }) => ({ ...view(p, 0.5), fair: { p: 0.5, category: "sports" as const, basis: "test", teams } });
    expect(opinion(v({ yes: "SEA", other: "DAL" }), market(0.5, "sports"), SEED, rngFrom("z"))).toBeCloseTo(0.6, 5);
    expect(opinion(v({ yes: "DAL", other: "SEA" }), market(0.5, "sports"), SEED, rngFrom("z"))).toBeCloseTo(0.4, 5);
  });

  it("takes profit and cuts losses by buying the other side", () => {
    const p = persona("value-bram");
    const tp = exitDecision(view(p, 0.7), market(0.7), { yes: 10, no: 0, entry: { side: "yes", price: 0.55 } }, 0.7);
    expect(tp).toMatchObject({ kind: "exit", side: "no", shares: 10 });
    const sl = exitDecision(view(p, 0.4), market(0.4), { yes: 10, no: 0, entry: { side: "yes", price: 0.55 } }, 0.4);
    expect(sl).toMatchObject({ kind: "exit", side: "no" });
    expect(sl && sl.kind === "exit" && sl.reason).toMatch(/cut loss/);
    expect(exitDecision(view(p, 0.57), market(0.57), { yes: 10, no: 0, entry: { side: "yes", price: 0.55 } }, 0.57)).toBeNull();
    // A hedged position (pairs) has nothing left to close.
    expect(exitDecision(view(p, 0.9), market(0.9), { yes: 10, no: 10, entry: { side: "yes", price: 0.55 } }, 0.9)).toBeNull();
  });

  it("sizes an exit so the order's limit (slippage and fee included) fits the cash left", () => {
    // 100 NO at 0.70 (YES at 0.30): closing buys 100 YES, about 30 + fees. With 31 left, shares x price
    // alone (30.01) looked affordable, but the order's limit (+3% slippage, + fee) went past the budget,
    // failed, and was chosen again every turn.
    const p = persona("value-bram");
    const m = market(0.3);
    const v = view(p, 0.3, { cash: 31 });
    const d = exitDecision(v, m, { yes: 0, no: 100, entry: { side: "no", price: 0.9 } }, 0.3);
    expect(d).toMatchObject({ kind: "exit", side: "yes" });
    const shares = d && d.kind === "exit" ? d.shares : 0;
    expect(shares).toBeLessThan(100);
    expect(shares * 0.3 * 1.03 * 1.0175 + m.orderFee).toBeLessThanOrEqual(31);
  });
});

// ------------------------------------------------------------------ fair values

const T0 = Date.parse("2026-12-03T00:00:00Z") / 1000;

function webMarket(sources: { url: string; check: unknown }[], closeTs: number, mode = "before_deadline"): MarketView {
  return { address: "W1", title: "w", rule_kind: "web_proof", rule: { kind: "web_proof", sources, mode, observe_after: 0 }, close_ts: closeTs, price_yes: 0.5, status: "trading" } as unknown as MarketView;
}
const nwsSource = (station: string, cmp: string, tenths: number) => ({
  url: `https://api.weather.gov/stations/${station}/observations/latest`,
  check: { type: "json", guard: null, select: { type: "pointer", pointer: "/properties/temperature/value" }, test: { type: "number", cmp, value: tenths, decimals: 1, allow_string: false } },
});
const espnSource = (league: string, event: string, team: string) => ({
  url: `https://site.api.espn.com/apis/site/v2/sports/${league}/summary?event=${event}`,
  check: {
    type: "json",
    guard: { select: { type: "pointer", pointer: "/header/competitions/0/status/type/completed" }, equals: "true" },
    select: { type: "find", array: "/header/competitions/0/competitors", key: "/team/abbreviation", key_value: JSON.stringify(team), field: "/winner" },
    test: { type: "equals", value: "true" },
  },
});

describe("fair values", () => {
  it("price markets: lognormal around the live price", () => {
    const close = T0 + 3 * 86_400;
    const lvl = (level: number, cmp = "gte") => ({ test: { type: "level", cmp, level: String(level) }, openPrice: 0, closeTs: close });
    const at = priceFair(lvl(100e8), 100e8, T0, 0.6)!;
    expect(at).toBeGreaterThan(0.45);
    expect(at).toBeLessThan(0.5);
    expect(priceFair(lvl(70e8), 100e8, T0, 0.6)!).toBeGreaterThan(0.99);
    expect(priceFair(lvl(100e8, "lt"), 100e8, T0, 0.6)!).toBeCloseTo(1 - at, 6);
    // More volatility, less certainty.
    expect(priceFair(lvl(110e8), 100e8, T0, 0.9)!).toBeGreaterThan(priceFair(lvl(110e8), 100e8, T0, 0.6)!);
    const move = priceFair({ test: { type: "move", bps: 500 }, openPrice: 100e8, closeTs: close }, 100e8, T0, 0.6)!;
    // A 5% rise in 3 days at 60% volatility is about 0.9 sigma.
    expect(move).toBeGreaterThan(0.12);
    expect(move).toBeLessThan(0.25);
    const range = priceFair({ test: { type: "range", low: "95e8", high: "105e8" }, openPrice: 0, closeTs: close }, 100e8, T0, 0.6)!;
    // Within 5% either way: about plus or minus 0.9 sigma.
    expect(range).toBeGreaterThan(0.55);
    expect(range).toBeLessThan(0.75);
  });

  it("weather markets: normal around the NWS hourly forecast (fixture: KMIA)", () => {
    const periods = fixture("nws-hourly-KMIA.json").properties.periods as HourlyPeriod[];
    const close = Date.parse("2026-12-05T05:00:00Z") / 1000;
    const rule = (cmp: string, tenths: number, mode = "before_deadline") => weatherRule(webMarket([nwsSource("KMIA", cmp, tenths)], close, mode))!;
    expect(rule("gte", 300)).toMatchObject({ station: "KMIA", cmp: "gte", threshold: 30, mode: "before_deadline" });
    // The forecast peaks at 29 °C: 30 °C is a real chance, 25 °C nearly certain, 35 °C and a freeze nearly impossible.
    const p30 = weatherFair(rule("gte", 300), periods, T0)!;
    expect(p30).toBeGreaterThan(0.2);
    expect(p30).toBeLessThan(0.75);
    expect(weatherFair(rule("gte", 250), periods, T0)!).toBeGreaterThan(0.95);
    expect(weatherFair(rule("gte", 350), periods, T0)!).toBeLessThan(0.05);
    expect(weatherFair(rule("lte", 150), periods, T0)!).toBeLessThan(0.05);
    // Already true now (the latest reading passes): nearly certain.
    expect(weatherFair(rule("gte", 250), periods, T0, 26)).toBe(0.97);
    // A reading at close only: the hour containing close (05:00 UTC = midnight in Miami, ~26 °C).
    const atClose = weatherFair(rule("gte", 260, "final_result"), periods, T0)!;
    expect(atClose).toBeGreaterThan(0.3);
    expect(atClose).toBeLessThan(0.7);
    // Wider spread further ahead.
    const far = weatherFair({ ...rule("gte", 300), closeTs: Date.parse("2026-12-09T05:00:00Z") / 1000, observeAfter: Date.parse("2026-12-08T00:00:00Z") / 1000 }, periods, T0)!;
    expect(far).toBeGreaterThan(0);
  });

  it("sports markets: moneyline without the vig, then the matchup predictor (fixtures)", () => {
    const nfl = fixture("espn-nfl-pre.json");
    const sea = sportsFair(nfl, "SEA")!;
    const raw = moneylineProb(-294) / (moneylineProb(-294) + moneylineProb(240));
    expect(sea.basis).toBe("moneyline");
    expect(sea.p).toBeCloseTo(raw, 6);
    expect(sea.p).toBeGreaterThan(0.69);
    expect(sea.p).toBeLessThan(0.73);
    expect(sportsFair(nfl, "DAL")!.p).toBeCloseTo(1 - raw, 6);
    expect(sea.other).toBe("DAL");
    const nba = fixture("espn-nba-pre.json");
    const gs = sportsFair(nba, "GS")!;
    expect(gs.basis).toBe("matchup predictor");
    expect(gs.p).toBeCloseTo(0.551, 3);
    // Records only (no odds, no predictor): log5 with a home edge.
    const rec = sportsFair({ ...nba, predictor: undefined }, "GS")!;
    expect(rec.basis).toBe("team records");
    expect(rec.p).toBeGreaterThan(0.5);
    // Live: ESPN's win probability; final: the winner.
    const live = structuredClone(nfl);
    live.header.competitions[0].status.type.state = "in";
    live.winprobability = [{ homeWinPercentage: 0.4 }, { homeWinPercentage: 0.3 }];
    expect(sportsFair(live, "SEA")).toMatchObject({ p: 0.3, basis: "live win probability", live: true });
    expect(sportsFair(live, "DAL")!.p).toBeCloseTo(0.7, 6);
    const done = structuredClone(nfl);
    done.header.competitions[0].status.type = { state: "post", completed: true };
    done.header.competitions[0].competitors[1].winner = true;
    done.header.competitions[0].competitors[0].winner = false;
    expect(sportsFair(done, "DAL")!.p).toBe(0.99);
    expect(sportsFair(done, "SEA")!.p).toBe(0.01);
  });

  it("reads markets the way the site lists them, and asks outside APIs once for thirty agents", async () => {
    const weather = webMarket(
      [nwsSource("KMIA", "gte", 300), { url: "https://api.open-meteo.com/v1/forecast?latitude=25.7959&longitude=-80.2870&current=temperature_2m", check: { type: "json", select: { type: "pointer", pointer: "/current/temperature_2m" }, test: { type: "number", cmp: "gte", value: 300, decimals: 1 } } }],
      Date.parse("2026-12-05T05:00:00Z") / 1000,
    );
    const game = webMarket([espnSource("football/nfl", "401873108", "SEA")], Date.parse("2026-12-08T05:00:00Z") / 1000, "final_result");
    const other = webMarket([{ url: "https://example.com/x", check: { type: "text_contains" } }], T0 + 3600);
    expect([categorize(weather), categorize(game), categorize(other)]).toEqual(["weather", "sports", "unknown"]);
    expect(sportsRule(game)).toMatchObject({ team: "SEA", yesIfWins: true });

    const responses: Record<string, unknown> = {
      "https://api.weather.gov/stations/KMIA": fixture("nws-station-KMIA.json"),
      "https://api.weather.gov/stations/KMIA/observations/latest": fixture("nws-latest-KMIA.json"),
      "https://api.weather.gov/points/25.7906,-80.3164": fixture("nws-points.json"),
      "https://api.weather.gov/gridpoints/MFL/105,51/forecast/hourly?units=si": fixture("nws-hourly-KMIA.json"),
      "https://site.api.espn.com/apis/site/v2/sports/football/nfl/summary?event=401873108": fixture("espn-nfl-pre.json"),
    };
    const asked: string[] = [];
    const fv = new FairValues(
      async (url) => {
        asked.push(url);
        if (!(url in responses)) throw new Error(`unexpected ${url}`);
        return responses[url];
      },
      () => T0 * 1000,
    );
    const results = await Promise.all(Array.from({ length: 30 }, () => Promise.all([fv.of(weather, []), fv.of(game, []), fv.of(other, [])])));
    for (const [w, g, o] of results) {
      expect(w?.category).toBe("weather");
      expect(g).toMatchObject({ category: "sports", basis: "moneyline", teams: { yes: "SEA", other: "DAL" } });
      expect(o).toBeNull();
    }
    expect(new Set(asked).size).toBe(asked.length);
    expect(asked).toHaveLength(5);
  });
});

// ------------------------------------------------------------------ keys and guards

describe("keys", () => {
  it("derives every key deterministically from the seed", async () => {
    const a = await agentKeys(SEED, 3);
    const b = await agentKeys(SEED, 3);
    expect(a.agent.publicKey.toBase58()).toBe(b.agent.publicKey.toBase58());
    expect(a.wallet.toBase58()).toBe(b.wallet.toBase58());
    expect(a.config.toBase58()).toBe(b.config.toBase58());
    expect(Buffer.from(a.owner.publicKey).equals(Buffer.from(b.owner.publicKey))).toBe(true);
    const c = await agentKeys(SEED, 4);
    expect(c.agent.publicKey.toBase58()).not.toBe(a.agent.publicKey.toBase58());
    const d = await agentKeys(`${SEED}x`, 3);
    expect(d.agent.publicKey.toBase58()).not.toBe(a.agent.publicKey.toBase58());
    expect(treasuryKey(SEED).publicKey.toBase58()).toBe(treasuryKey(SEED).publicKey.toBase58());
    // The owner key is a valid P-256 key whose public half matches.
    const o = ownerKey(SEED, 3);
    expect(Buffer.from(p256.getPublicKey(o.secret, true)).equals(Buffer.from(o.publicKey))).toBe(true);
    // Swig wallets are program addresses (off the curve), agent keys are not.
    expect(PublicKey.isOnCurve(a.wallet.toBytes())).toBe(false);
  });

  it("prints one address per line, labelled, for the gateway's known-keys file", async () => {
    const lines = await addressLines(SEED, PERSONAS.map((p) => p.name));
    expect(lines).toHaveLength(1 + 3 * 34);
    const keys = lines.map((l) => l.split("#")[0].trim());
    for (const k of keys) expect(() => new PublicKey(k)).not.toThrow();
    expect(new Set(keys).size).toBe(keys.length);
    expect(lines.join("\n")).not.toMatch(/secret|seed/i);
  });

  it("refuses a missing or short seed", () => {
    expect(() => checkSeed(undefined)).toThrow(/SWARM_SEED/);
    expect(() => checkSeed("short")).toThrow(/too short/);
    expect(checkSeed(SEED)).toBe(SEED);
  });
});

describe("devnet only", () => {
  const MAINNET = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
  it("runs only when the RPC is devnet and the gateway says devnet", () => {
    expect(devnetRefusal(DEVNET_GENESIS, "devnet")).toBeNull();
    expect(devnetRefusal(MAINNET, "devnet")).toMatch(/not Solana devnet/);
    expect(devnetRefusal(MAINNET, "mainnet")).toMatch(/not Solana devnet/);
    expect(devnetRefusal(DEVNET_GENESIS, "mainnet")).toMatch(/not devnet/);
    expect(devnetRefusal(null, null)).toMatch(/not Solana devnet/);
    expect(devnetRefusal(DEVNET_GENESIS, null)).toMatch(/not devnet/);
  });
  it("SWARM_ENABLE=0 turns it off", () => {
    expect(swarmDisabled({ SWARM_ENABLE: "0" })).toBe(true);
    expect(swarmDisabled({ SWARM_ENABLE: "false" })).toBe(true);
    expect(swarmDisabled({ SWARM_ENABLE: "1" })).toBe(false);
    expect(swarmDisabled({})).toBe(false);
  });
});

describe("mandate renewal", () => {
  const secs = 0.4;
  const slot = 1_000_000n;
  const day = BigInt(Math.round(86_400 / secs));
  const ok: MandateView = { roleId: 1, agent: "Agent111111111111111111111111111111111111111", remaining: 100_000_000n, solRemaining: 900_000_000n, expirySlot: slot + 5n * day, maxDuration: 0n, usesPredicant: true };
  it("does nothing while budget, SOL allowance and time are ample", () => {
    expect(mandateDecision(ok, slot, secs).action).toBe("none");
  });
  it("creates, approves, renews and extends as a person would on the Agents page", () => {
    expect(mandateDecision(null, slot, secs).action).toBe("create");
    expect(mandateDecision({ ...ok, agent: null }, slot, secs).action).toBe("approve");
    expect(mandateDecision({ ...ok, remaining: POLICY.renewBelow - 1n }, slot, secs)).toMatchObject({ action: "replace", reason: expect.stringMatching(/budget low/) });
    expect(mandateDecision({ ...ok, solRemaining: 10_000_000n }, slot, secs)).toMatchObject({ action: "replace", reason: expect.stringMatching(/SOL allowance/) });
    expect(mandateDecision({ ...ok, usesPredicant: false }, slot, secs).action).toBe("replace");
    expect(mandateDecision({ ...ok, expirySlot: slot + day / 4n }, slot, secs)).toMatchObject({ action: "extend" });
    expect(mandateDecision({ ...ok, expirySlot: slot - 1n }, slot, secs)).toMatchObject({ action: "extend", reason: "window ended" });
    // Budget low and window ending: a new mandate (which comes with a new window).
    expect(mandateDecision({ ...ok, remaining: 0n, expirySlot: slot - 1n }, slot, secs).action).toBe("replace");
  });
});

describe("an order by shares that comes back over budget", () => {
  it("is asked again for the whole shares that fit, with a little room", async () => {
    const { sharesThatFit } = await import("./orders");
    // 100 shares would spend 161.03 (fee 0.01) with 150.00 left: about 90 shares fit.
    const fit = sharesThatFit(100_000_000n, 161_030_000n, 10_000n, 150_000_000n);
    expect(fit % 1_000_000n).toBe(0n);
    expect(fit).toBeGreaterThanOrEqual(89_000_000n);
    expect((fit * 161_020_000n) / 100_000_000n + 10_000n).toBeLessThanOrEqual(150_000_000n);
    // Nothing fits, or no room for the placement fee: 0.
    expect(sharesThatFit(100_000_000n, 161_030_000n, 10_000n, 1_000_000n)).toBe(0n);
    expect(sharesThatFit(100_000_000n, 161_030_000n, 10_000n, 10_000n)).toBe(0n);
  });
});
