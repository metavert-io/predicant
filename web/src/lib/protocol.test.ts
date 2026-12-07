/**
 * Cross-checks the TypeScript ports against values computed by the Rust
 * program code (rust-vectors.json is printed by a small Rust program that
 * calls predicant::state::EventSpec::event_id, predicant::lmsr and
 * predicant::clearing directly; see web/README.md, "Test vectors").
 */
import { BorshCoder, Idl } from "@anchor-lang/core";
import BN from "bn.js";
import { Connection, PublicKey } from "@solana/web3.js";
import type { CreateParams } from "./actions";
import { createMarketArgs, newProgram } from "./chain";
import { describe, expect, it } from "vitest";
import idl from "../idl/predicant.json";
import { E12, fee, findMask, MAX_ORDER_SHARES, maxBuyLimit, quote, sharesForBudget, sidePrice, PendingOrder } from "./clearing";
import { SIDE } from "./constants";
import { bytesToHex, encodeEventSpec, encodeStatement, eventIdHex, EventSpec, hexToBytes, PriceTestSpec, PythRuleSpec, statementDigest, WebRuleSpec } from "./eventspec";
import { cost, costQ64, FX_ONE, netPriceYesFx, opening, priceYes, priceYesFx, priceYesQ64, split, stateFromPrice, worstCaseLoss } from "./lmsr";
import { batchPda, hostHash, marketPda, sourcePda, webProofPda, witnessPda, yesMintPda } from "./pda";
import { ruleSymbolic, ruleText, title } from "./render";
import {
  decimalInExpo,
  moveLevel,
  marketDataUrl,
  MAX_PRICE_GAP_BPS,
  MIN_DAILY_VOLUME_USD,
  OPEN_PRICE_MAX_AGE_SECS,
  PRICE_WITNESS_WINDOW_SECS,
  priceCheck,
  PRICE_SOURCES,
  priceTestFromSpec,
  pythRuleView,
  VOLUME_MAX_AGE_SECS,
  volumeCheck,
} from "./price";
import { FEEDS } from "./constants";
import v from "./rust-vectors.json";
import { AIRPORTS } from "./airports";
import { ECB_CURRENCIES } from "./fx";
import type { CheckJson, RuleKind, RuleView } from "./types";
import {
  agreementLine,
  challengeThreshold,
  defaultThreshold,
  draftFromJson,
  draftToJson,
  ecbTemplate,
  espnMlbSideSource,
  espnTemplate,
  faultTolerance,
  metarTemplate,
  mlbTemplate,
  recognize,
  recoverAddress,
  ruleSources,
  settleExamples,
  cricketTemplate,
  urlHost,
  validThresholds,
  verifySightings,
  webRuleProblem,
  webRuleView,
  withEarliestFinal,
} from "./webproof";

const SOL_FEED = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";
const BTC_FEED = "e62df6c8b4a85fe1a67db44dc12de5db330f7ac66b72dc658afedf0f4a415b43";
const CREATOR = new PublicKey("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM");
const WSOL = "So11111111111111111111111111111111111111112";
const CBBTC = "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij";
const FOUR = ["11", "22", "33", "44"].map((x) => "0x" + x.repeat(20));

/** A template's draft with its numeric test values as JSON numbers, as rule_json writes them. */
function numericValues<D extends { sources: Array<{ url: string; check: CheckJson }> }>(d: D): D {
  return {
    ...d,
    sources: d.sources.map((x) => (x.check.type === "json" && x.check.test.type === "number" ? { ...x, check: { ...x.check, test: { ...x.check.test, value: Number(x.check.test.value) } } } : x)),
  };
}
/** A price rule as the tool's `price(...)` builds it. */
const price = (feedId: string, expo: number, mint: string, test: PriceTestSpec, maxConfBps: number, maxDelaySecs: number, witnesses: string[], threshold: number): PythRuleSpec => ({
  kind: "pyth_price",
  feedId,
  expo,
  mint,
  test,
  maxConfBps,
  maxDelaySecs,
  witnesses,
  threshold,
});

const LEVEL_CHECK: CheckJson = { type: "json", guard: null, select: { type: "find", array: "/items", key: "/id", key_value: "7", field: "/value" }, test: { type: "floor", cmp: "lt", value: -42 } };

const specs: Record<string, EventSpec> = {
  pyth: { version: 1, closeTs: 1_796_000_000, rule: price(SOL_FEED, -8, WSOL, { type: "level", cmp: "gte", level: 8_000_000_000n }, 100, 60, FOUR, 3) },
  pyth_lt: { version: 1, closeTs: 1_765_000_123, rule: price(SOL_FEED, -2, CBBTC, { type: "level", cmp: "lt", level: -123n }, 250, 3600, ["0x" + "01".repeat(20)], 1) },
  pyth_move_up: { version: 1, closeTs: 1_796_100_000, rule: price(SOL_FEED, -8, WSOL, { type: "move", bps: 500 }, 100, 120, FOUR, 3) },
  pyth_move_down: { version: 1, closeTs: 1_796_200_000, rule: price(BTC_FEED, -8, CBBTC, { type: "move", bps: -250 }, 50, 120, FOUR.slice(0, 3), 3) },
  pyth_move_tiny: { version: 1, closeTs: 1_796_300_000, rule: price(SOL_FEED, -8, WSOL, { type: "move", bps: 1 }, 10_000, 86_400, ["aa", "bb", "cc", "dd", "ee"].map((x) => "0x" + x.repeat(20)), 4) },
  pyth_move_big_fall: { version: 1, closeTs: 1_796_300_001, rule: price(SOL_FEED, -8, WSOL, { type: "move", bps: -9_999 }, 100, 120, FOUR, 4) },
  pyth_range: { version: 1, closeTs: 1_796_400_000, rule: price(BTC_FEED, -8, CBBTC, { type: "range", low: 9_000_000_000_000n, high: 9_512_345_678_900n }, 100, 120, FOUR, 3) },
  pyth_range_unknown_feed: {
    version: 1,
    closeTs: 1_796_500_000,
    rule: price("ab".repeat(32), -6, "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU", { type: "range", low: 0n, high: 1n }, 100, 120, FOUR, 3),
  },
  supply: { version: 1, closeTs: 1_800_000_000, rule: { kind: "token_supply", mint: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU", cmp: "gt", threshold: 1_000_000_000_000n } },
  balance: { version: 1, closeTs: 1_797_000_000, rule: { kind: "token_balance", account: "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE", cmp: "gte", threshold: 10_000_000_000n } },
  web_text: {
    version: 1,
    closeTs: 1_799_000_000,
    rule: {
      kind: "web_proof",
      sources: [{ url: "https://example.org/news/launch", check: { type: "text_contains", text: "Launched ✓ Café", marker: "Example News", visible: true, case_insensitive: false } }],
      sourcesNeeded: 1,
      witnesses: ["0x" + "11".repeat(20), "0x" + "22".repeat(20), "0x" + "33".repeat(20)],
      threshold: 3,
      maxAgeSecs: 120,
      graceSecs: 3600,
      mode: "before_deadline",
      observeAfter: 0,
    },
  },
  web_espn: {
    version: 1,
    closeTs: 1_799_100_000,
    rule: {
      ...(espnTemplate({ sport: "basketball", league: "nba", event: "401704567", team: "bos" }) as unknown as WebRuleSpec),
      kind: "web_proof",
      witnesses: ["aa", "bb", "cc", "dd"].map((x) => "0x" + x.repeat(20)),
      threshold: 3,
      maxAgeSecs: 300,
      graceSecs: 86_400,
      mode: "final_result",
      observeAfter: 1_799_109_000,
    },
  },
  web_number: {
    version: 1,
    closeTs: 1_799_200_000,
    rule: {
      kind: "web_proof",
      sources: [
        {
          url: "https://api.weather.gov/stations/KNYC/observations/latest",
          check: { type: "json", guard: null, select: { type: "pointer", pointer: "/properties/temperature/value" }, test: { type: "number", cmp: "gte", value: -125, decimals: 1, allow_string: true } },
        },
      ],
      sourcesNeeded: 1,
      witnesses: ["0x" + "01".repeat(20)],
      threshold: 1,
      maxAgeSecs: 600,
      graceSecs: 7200,
      mode: "before_deadline",
      observeAfter: 1_799_150_000,
    },
  },
  pyth_ne: { version: 1, closeTs: 1_765_000_000, rule: price(SOL_FEED, 0, WSOL, { type: "level", cmp: "ne", level: 5n }, 1, 1, FOUR.slice(0, 3), 3) },
  web_floor: {
    version: 1,
    closeTs: 1_796_600_000,
    rule: { kind: "web_proof", sources: [{ url: marketDataUrl(WSOL, 0), check: volumeCheck(WSOL, 0) }], sourcesNeeded: 1, witnesses: FOUR, threshold: 3, maxAgeSecs: 600, graceSecs: 3600, mode: "final_result", observeAfter: 0 },
  },
  web_floor_lt: {
    version: 1,
    closeTs: 1_796_700_000,
    rule: {
      kind: "web_proof",
      sources: [{ url: "https://api.example.org/v1/level", check: LEVEL_CHECK }],
      sourcesNeeded: 1,
      witnesses: ["0x" + "05".repeat(20)],
      threshold: 1,
      maxAgeSecs: 300,
      graceSecs: 600,
      mode: "before_deadline",
      observeAfter: 1_796_650_000,
    },
  },
  // Two sources, both must agree: MLB's Stats API and ESPN's summary of the same game, by side.
  web_two_all: {
    version: 1,
    closeTs: 1_799_300_000,
    rule: {
      kind: "web_proof",
      sources: [mlbTemplate({ gamePk: "778412", side: "home" }).sources[0], espnMlbSideSource({ event: "401816943", side: "home" })],
      sourcesNeeded: 2,
      witnesses: ["aa", "bb", "cc", "dd"].map((x) => "0x" + x.repeat(20)),
      threshold: 3,
      maxAgeSecs: 300,
      graceSecs: 172_800,
      mode: "final_result",
      observeAfter: 1_799_310_000,
    },
  },
  // Two sources, any one is enough.
  web_two_any: {
    version: 1,
    closeTs: 1_799_400_000,
    rule: {
      kind: "web_proof",
      sources: [
        {
          url: "https://api.weather.gov/stations/KNYC/observations/latest",
          check: { type: "json", guard: null, select: { type: "pointer", pointer: "/properties/temperature/value" }, test: { type: "number", cmp: "gte", value: 300, decimals: 1, allow_string: false } },
        },
        { url: "https://example.org/weather/central-park", check: { type: "text_contains", text: "30 °C", marker: "Central Park", visible: true, case_insensitive: true } },
      ],
      sourcesNeeded: 1,
      witnesses: ["11", "22", "33", "44"].map((x) => "0x" + x.repeat(20)),
      threshold: 3,
      maxAgeSecs: 300,
      graceSecs: 21_600,
      mode: "before_deadline",
      observeAfter: 0,
    },
  },
  // The create page's world-weather template (METAR, whole °C).
  web_metar: {
    version: 1,
    closeTs: 1_796_752_800,
    rule: { kind: "web_proof", ...numericValues(metarTemplate({ icao: "EGLL", cmp: "gte", celsius: "12" })), witnesses: FOUR, threshold: 3 },
  },
  // The create page's exchange-rate template (the ECB's euro reference rate).
  web_ecb: {
    version: 1,
    closeTs: 1_797_346_800,
    rule: { kind: "web_proof", ...numericValues(ecbTemplate({ currency: "INR", date: "2026-12-15", cmp: "gte", rate: "101" })), witnesses: FOUR, threshold: 3 },
  },
  // Three sources, at least two must agree.
  web_three_two: {
    version: 1,
    closeTs: 1_799_500_000,
    rule: {
      kind: "web_proof",
      sources: [
        { url: marketDataUrl(WSOL, 0), check: volumeCheck(WSOL, 0) },
        { url: marketDataUrl(WSOL, 1), check: volumeCheck(WSOL, 1) },
        { url: "https://api.example.org/v1/level", check: LEVEL_CHECK },
      ],
      sourcesNeeded: 2,
      witnesses: FOUR,
      threshold: 3,
      maxAgeSecs: 600,
      graceSecs: 3600,
      mode: "final_result",
      observeAfter: 0,
    },
  },
  // The ESPN template on a soccer game (its rule text says a draw is NO).
  web_soccer: {
    version: 1,
    closeTs: 1_797_092_100,
    rule: {
      ...(espnTemplate({ sport: "soccer", league: "fra.1", event: "401876370", team: "PSG" }) as unknown as WebRuleSpec),
      kind: "web_proof",
      witnesses: FOUR,
      threshold: 3,
      graceSecs: 172_800,
      observeAfter: 1_797_092_100,
    },
  },
  // The cricket template for a Test, exactly as it builds it (grace included).
  web_cricket: {
    version: 1,
    closeTs: 1_796_782_800,
    rule: {
      ...(cricketTemplate({ league: "24270", event: "1528711", team: "AUS", multiDay: true }) as unknown as WebRuleSpec),
      kind: "web_proof",
      witnesses: FOUR,
      threshold: 3,
      observeAfter: 1_796_782_800,
    },
  },
};

describe("EventSpec borsh and event id", () => {
  for (const [name, spec] of Object.entries(specs)) {
    const want = (v.events as Record<string, { borsh: string; event_id: string }>)[name];
    it(`${name}: bytes and sha256 match Rust`, () => {
      expect(bytesToHex(encodeEventSpec(spec))).toBe(want.borsh);
      expect(eventIdHex(spec)).toBe(want.event_id);
    });
  }

  it("matches Anchor's borsh coder for the IDL's EventSpec type", () => {
    const coder = new BorshCoder(idl as unknown as Idl);
    const pythRule = (test: unknown) => ({
      PythPrice: {
        feed_id: Array.from(hexToBytes(SOL_FEED)),
        expo: -8,
        mint: new PublicKey(WSOL),
        test,
        max_conf_bps: 100,
        max_delay_secs: 120,
        witnesses: FOUR.map((w) => Array.from(hexToBytes(w))),
        threshold: 3,
      },
    });
    // The raw IDL keeps the Rust names (Program converts them to camelCase).
    const cases: Array<[unknown, PriceTestSpec]> = [
      [{ Level: { cmp: { Gte: {} }, level: new BN(8_000_000_000) } }, { type: "level", cmp: "gte", level: 8_000_000_000n }],
      [{ Move: { bps: -250 } }, { type: "move", bps: -250 }],
      [{ Range: { low: new BN(7_000_000_000), high: new BN(8_000_000_000) } }, { type: "range", low: 7_000_000_000n, high: 8_000_000_000n }],
    ];
    for (const [anchorTest, test] of cases) {
      const anchorBytes = coder.types.encode("EventSpec", { version: 1, rule: pythRule(anchorTest), close_ts: new BN(1_796_000_000) });
      const ours = encodeEventSpec({ version: 1, closeTs: 1_796_000_000, rule: price(SOL_FEED, -8, WSOL, test, 100, 120, FOUR, 3) });
      expect(bytesToHex(new Uint8Array(anchorBytes))).toBe(bytesToHex(ours));
    }
    // A JSON check's Floor test (the volume check) sits between Equals and Number.
    const web = specs.web_floor.rule as WebRuleSpec;
    const anchorWeb = coder.types.encode("EventSpec", {
      version: 1,
      rule: {
        WebProof: {
          sources: [
            {
              url: web.sources[0].url,
              check: { Json: { guard: null, select: { Pointer: { pointer: `/${WSOL}/usd_24h_vol` } }, test: { Floor: { cmp: { Gte: {} }, value: new BN(50_000_000) } } } },
            },
          ],
          sources_needed: 1,
          witnesses: FOUR.map((w) => Array.from(hexToBytes(w))),
          threshold: 3,
          max_age_secs: 600,
          grace_secs: 3600,
          mode: { FinalResult: {} },
          observe_after: new BN(0),
        },
      },
      close_ts: new BN(1_796_600_000),
    });
    expect(bytesToHex(new Uint8Array(anchorWeb))).toBe(bytesToHex(encodeEventSpec(specs.web_floor)));
  });

  it("refuses values that do not fit their field", () => {
    expect(() => encodeEventSpec({ ...specs.supply, rule: { kind: "token_supply", mint: CREATOR.toBase58(), cmp: "gt", threshold: -1n } })).toThrow();
  });
});

describe("PDAs", () => {
  it("derive the same addresses as the Rust SDK", () => {
    for (const name of Object.keys(specs)) {
      const want = (v.events as Record<string, { event_id: string; market: string; batch3: string; yes_mint: string; web_record: string }>)[name];
      const market = marketPda(hexToBytes(want.event_id), CREATOR);
      expect(market.toBase58()).toBe(want.market);
      expect(batchPda(market, 3n).toBase58()).toBe(want.batch3);
      expect(yesMintPda(market).toBase58()).toBe(want.yes_mint);
      expect(webProofPda(market).toBase58()).toBe(want.web_record);
    }
  });

  it("witness and web source records: [\"witness\", address] and [\"source\", sha256(lowercase host)]", () => {
    expect(bytesToHex(hostHash(v.pdas.host))).toBe(v.pdas.host_hash);
    expect(sourcePda(v.pdas.host).toBase58()).toBe(v.pdas.source);
    expect(witnessPda("0x" + v.pdas.witness_address).toBase58()).toBe(v.pdas.witness);
  });
});

/** A rule spec as the view the gateway shows (rule_json), built by the TypeScript side. */
function viewOf(spec: EventSpec): { kind: RuleKind; rule: RuleView } {
  const r = spec.rule;
  if (r.kind === "web_proof") {
    return {
      kind: r.kind,
      rule: webRuleView({ sources: r.sources, sources_needed: r.sourcesNeeded, witnesses: r.witnesses, threshold: r.threshold, max_age_secs: r.maxAgeSecs, grace_secs: r.graceSecs, mode: r.mode, observe_after: r.observeAfter }) as unknown as RuleView,
    };
  }
  if (r.kind === "pyth_price")
    return {
      kind: r.kind,
      rule: pythRuleView({
        feed_id: r.feedId,
        expo: r.expo,
        mint: r.mint,
        test: priceTestFromSpec(r.test),
        max_conf_bps: r.maxConfBps,
        max_delay_secs: r.maxDelaySecs,
        witnesses: r.witnesses,
        threshold: r.threshold,
      }) as unknown as RuleView,
    };
  if (r.kind === "token_supply") return { kind: r.kind, rule: { mint: r.mint, cmp: r.cmp, threshold: Number(r.threshold) } };
  return { kind: r.kind, rule: { account: r.account, cmp: r.cmp, threshold: Number(r.threshold) } };
}

describe("the METAR and ECB templates' tables (airports.rs, render.rs)", () => {
  it("lists the same airports, with the same names, as the SDK", () => {
    expect(AIRPORTS.map(([icao, city, country, name]) => [icao, name, city, country])).toEqual((v as unknown as { airports: string[][] }).airports);
  });
  it("names the same currencies the same way as the SDK", () => {
    expect(ECB_CURRENCIES.map((c) => [...c])).toEqual((v as unknown as { ecb_currencies: string[][] }).ecb_currencies);
  });
});

describe("rules in words and as code (render.rs, view.rs)", () => {
  const ev = v.events as unknown as Record<string, { title: string; rule_text: string; rule_symbolic: string; rule_json: Record<string, unknown> }>;
  for (const [name, spec] of Object.entries(specs)) {
    it(`${name}: title, rule_text and rule_symbolic match the Rust SDK`, () => {
      const { kind, rule } = viewOf(spec);
      expect(title(kind, rule, spec.closeTs)).toBe(ev[name].title);
      expect(ruleText(kind, rule, spec.closeTs)).toBe(ev[name].rule_text);
      expect(ruleSymbolic(kind, rule, spec.closeTs, v.created_ts)).toBe(ev[name].rule_symbolic);
    });
  }

  it("price rules: the view's fields match rule_json exactly", () => {
    for (const name of Object.keys(specs).filter((k) => k.startsWith("pyth"))) {
      const { rule } = viewOf(specs[name]);
      const want = { ...ev[name].rule_json };
      delete want.kind;
      // The SDK names unknown feeds' symbol and account null; the TypeScript view leaves them out.
      const got = JSON.parse(JSON.stringify(rule)) as Record<string, unknown>;
      for (const k of ["feed_symbol", "feed_account"]) if (want[k] === null) delete want[k];
      expect(got, name).toEqual(want);
    }
  });

  it("web rules: the view's fields (check JSON, check_text, challenge threshold) match rule_json", () => {
    for (const name of Object.keys(specs).filter((k) => k.startsWith("web_"))) {
      const { rule } = viewOf(specs[name]);
      const want = ev[name].rule_json;
      for (const k of ["url", "host", "check", "check_text", "sources", "sources_needed", "witnesses", "threshold", "max_age_secs", "grace_secs", "mode", "observe_after", "fault_tolerance", "challenge_threshold"]) {
        expect(rule[k], `${name}.${k}`).toEqual(want[k]);
      }
    }
  });

  it("a retired question reads the same as the CLI says", () => {
    const q = v.retired_question;
    const rule = q.rule_json as unknown as RuleView;
    expect(title("question", rule, q.close_ts)).toBe(q.title);
    expect(ruleText("question", rule, q.close_ts)).toBe(q.rule_text);
    expect(ruleSymbolic("question", rule, q.close_ts, v.created_ts)).toBe(q.rule_symbolic);
  });

  it("challenge thresholds match web::challenge_threshold (f + 1)", () => {
    for (const [n, k, want] of v.challenge_thresholds) expect(challengeThreshold(n, k)).toBe(want);
  });

  it("BFT thresholds: f = n − k, n ≥ 3f + 1, k ≤ 4, as create_market::validate", () => {
    for (const t of v.thresholds) {
      expect(faultTolerance(t.n, t.k), `f for ${t.k} of ${t.n}`).toBe(t.f);
      expect(validThresholds(t.n).includes(t.k), `${t.k} of ${t.n}`).toBe(t.valid);
    }
    // 1–3 witnesses: all must sign; 4: 3 of 4; 5: 4 of 5.
    expect([1, 2, 3, 4, 5].map(defaultThreshold)).toEqual([1, 2, 3, 3, 4]);
  });

  it("url hosts match state::url_host (credentials, backslashes, ports, IP literals refused)", () => {
    for (const h of v.hosts) expect(urlHost(h.url), h.url).toBe(h.host);
  });

  it("settle examples name the right thresholds and a template's own terms", () => {
    const { rule } = viewOf(specs.web_espn);
    const [yes, no, invalid] = settleExamples(rule as never, specs.web_espn.closeTs);
    expect(yes.body).toContain("BOS");
    expect(yes.body).toContain("3 of the 4");
    expect(no.body).toContain("2 witnesses");
    expect(invalid.body).toContain("0.50");
    // A market that pays its averaged closing price on INVALID says so, not 0.50.
    const [, , avg] = settleExamples(rule as never, specs.web_espn.closeTs, { terms: "closing_average" });
    expect(avg.body).toContain("averaged closing price");
    expect(avg.body).not.toContain("0.50");
  });

  it("settle examples say a before-deadline YES can't be challenged", () => {
    const { rule } = viewOf(specs.web_number);
    const [yes, no, invalid] = settleExamples(rule as never, specs.web_number.closeTs);
    expect(yes.body).toContain("Nothing seen later or on another source can undo it.");
    expect(no.body).toContain("saw the check hold before");
    expect(invalid.body).toContain("(a YES can't be challenged)");
    const final = settleExamples(viewOf(specs.web_espn).rule as never, specs.web_espn.closeTs);
    expect(final[0].body).toContain("until 60 seconds after the claim was posted");
    expect(final[0].body).not.toContain("same minute");
  });

  it("the advanced editor starts from the template with its earliest-final time", () => {
    const t = espnTemplate({ sport: "basketball", league: "nba", event: "401", team: "BOS" });
    expect(t.observeAfter).toBe(0);
    const d = withEarliestFinal(t, 1_799_109_000);
    expect(draftFromJson(draftToJson(d)).observeAfter).toBe(1_799_109_000);
    expect(withEarliestFinal(t, null).observeAfter).toBe(0);
    expect(withEarliestFinal(t, Number.NaN).observeAfter).toBe(0);
  });

  it("templates are guarded, valid final-result rules, and only exact template rules get a friendly headline", () => {
    const r = specs.web_espn.rule as WebRuleSpec;
    const s0 = r.sources[0];
    expect(webRuleProblem(r)).toBeNull();
    expect(recognize({ url: s0.url, check: s0.check, mode: r.mode })?.id).toBe("espn");
    expect(recognize({ url: s0.url, check: s0.check, mode: "before_deadline" })).toBeNull();
    const noGuard = { ...r, sources: [{ ...s0, check: { ...s0.check, guard: null } as CheckJson }] };
    expect(webRuleProblem(noGuard)).toMatch(/guard/);
    expect(webRuleProblem({ ...r, threshold: 2 })).toMatch(/3 to 4/);
    expect(webRuleProblem({ ...r, witnesses: [...r.witnesses, "0x" + "ee".repeat(20)], threshold: 5 })).toMatch(/4 must sign/);
    expect(webRuleProblem(r, r.observeAfter - r.graceSecs - 1)).toMatch(/earliest final/);
  });

  it("several sources: each is checked, none twice, and sources_needed between 1 and their number", () => {
    const two = specs.web_two_all.rule as WebRuleSpec;
    expect(webRuleProblem(two)).toBeNull();
    expect(webRuleProblem({ ...two, sourcesNeeded: 1 })).toBeNull();
    expect(webRuleProblem({ ...two, sourcesNeeded: 0 })).toMatch(/between 1 and/);
    expect(webRuleProblem({ ...two, sourcesNeeded: 3 })).toMatch(/between 1 and/);
    expect(webRuleProblem({ ...two, sources: [two.sources[0], two.sources[0]] })).toMatch(/same as source 1/);
    expect(webRuleProblem({ ...two, sources: [...two.sources, two.sources[0], two.sources[1]] })).toMatch(/1 to 3 sources/);
    expect(webRuleProblem({ ...two, sources: [two.sources[0], { ...two.sources[1], url: "http://insecure.example.com/x" }] })).toMatch(/^Source 2: .*https/);
    // The advanced editor round-trips a multi-source draft.
    const d = { sources: two.sources, sourcesNeeded: 1, mode: two.mode, maxAgeSecs: two.maxAgeSecs, graceSecs: two.graceSecs, observeAfter: two.observeAfter };
    expect(draftFromJson(draftToJson(d))).toEqual(d);
    // An old one-source document still reads, as every source needed.
    expect(draftFromJson(draftToJson({ ...d, sources: [two.sources[0]] })).sourcesNeeded).toBe(1);
  });

  it("the agreement of sources in words", () => {
    const line = (name: string) => agreementLine(viewOf(specs[name]).rule as never);
    expect(line("web_two_all")).toBe("Settles when 2 of 2 sources agree; any listed source showing the opposite around the claim voids it.");
    expect(line("web_two_any")).toBe("Settles when any 1 of 2 sources shows the result; a YES can't be voided once shown; a NO is voided if witnesses saw it hold on any listed source before close.");
    expect(line("web_three_two")).toBe("Settles when 2 of 3 sources agree; any listed source showing the opposite around the claim voids it.");
    expect(line("web_espn")).toMatch(/^Settles on this one source/);
    // A view from before sources were lists still reads as one source.
    const old = { ...(viewOf(specs.web_espn).rule as Record<string, unknown>) };
    delete old.sources;
    delete old.sources_needed;
    expect(ruleSources(old as never)).toHaveLength(1);
    expect(ruleText("web_proof", old as never, specs.web_espn.closeTs)).toBe((v.events as Record<string, { rule_text: string }>).web_espn.rule_text);
  });
});

describe("price markets (instructions/price.rs)", () => {
  const p = v.price;
  it("the fixed sources, checks and constants match the program", () => {
    expect(PRICE_SOURCES).toBe(p.price_sources);
    p.sources.forEach((src, i) => {
      expect(marketDataUrl(p.mint, i)).toBe(src.market_data_url);
      expect(volumeCheck(p.mint, i)).toEqual(src.volume_check);
      expect(priceCheck(p.mint, i)).toEqual(src.price_check);
    });
    expect([MIN_DAILY_VOLUME_USD, VOLUME_MAX_AGE_SECS, PRICE_WITNESS_WINDOW_SECS, MAX_PRICE_GAP_BPS, OPEN_PRICE_MAX_AGE_SECS]).toEqual([
      p.min_daily_volume_usd,
      p.volume_max_age_secs,
      p.price_witness_window_secs,
      p.max_price_gap_bps,
      p.open_price_max_age_secs,
    ]);
  });

  it("a move market's level once open is render::move_level's, figure for figure", () => {
    const levels = (p as unknown as { move_levels: Array<{ open: string; expo: number; bps: number; level: string }> }).move_levels;
    expect(levels.length).toBeGreaterThan(10);
    for (const l of levels) expect(moveLevel(BigInt(l.open), l.expo, l.bps), `${l.open} ${l.expo} ${l.bps}`).toBe(l.level);
  });

  it("decimal_in_expo reads witnessed prices exactly as the program does", () => {
    for (const d of p.decimals) expect(decimalInExpo(d.text, d.expo)?.toString() ?? null, `${d.text} at ${d.expo}`).toBe(d.value);
  });

  it("the feed table names the same mints and accounts as feeds.rs", () => {
    expect(FEEDS.map((f) => ({ symbol: f.symbol, feed_id: f.feedIdHex, account: f.account, expo: f.expo, mint: f.mint }))).toEqual(p.feeds);
  });
});

describe("witness statements and signatures", () => {
  for (const w of v.witness) {
    it(`${w.spec} statement (${w.result === 1 ? "holds" : "does not hold"}): borsh, digest and the recovered signer match the program`, () => {
      const r = specs[w.spec].rule as WebRuleSpec;
      const statement = { url: r.sources[0].url, check: r.sources[0].check, fetchedAt: w.fetched_at, httpStatus: w.http_status, contentSha256: w.content_sha256, extracted: w.extracted, result: w.result };
      expect(bytesToHex(encodeStatement(statement))).toBe(w.borsh);
      expect(bytesToHex(statementDigest(statement))).toBe(w.digest);
      expect(recoverAddress(statementDigest(statement), hexToBytes(w.signature))).toBe("0x" + w.address);
    });
  }

  it("verifySightings marks a good signature, a wrong result and an unlisted signer", () => {
    const w = v.witness[0];
    const r = specs.web_espn.rule as WebRuleSpec;
    const sighting = { witness: "0x" + w.address, fetched_at: w.fetched_at, http_status: w.http_status, content_sha256: w.content_sha256, extracted: w.extracted, signature: w.signature };
    const listed = { url: r.sources[0].url, check: r.sources[0].check, witnesses: [...r.witnesses, "0x" + w.address] };
    expect(verifySightings(listed, [sighting], 1)[0]).toMatchObject({ ok: true, listed: true });
    expect(verifySightings(listed, [sighting], 2)[0].ok).toBe(false);
    expect(verifySightings({ ...listed, witnesses: r.witnesses }, [sighting], 1)[0]).toMatchObject({ ok: true, listed: false });
  });

  it("refuses high-s (malleable) signatures, as the program does", () => {
    const w = v.witness[0];
    const sig = hexToBytes(w.signature);
    const n = 0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141n;
    const s = BigInt("0x" + bytesToHex(sig.subarray(32, 64)));
    const high = hexToBytes((n - s).toString(16).padStart(64, "0"));
    const flipped = new Uint8Array(sig);
    flipped.set(high, 32);
    flipped[64] = sig[64] === 27 ? 28 : 27;
    expect(recoverAddress(hexToBytes(w.digest), flipped)).toBeNull();
  });
});

describe("trading fee (clearing::fee)", () => {
  it("matches the program on every vector, exactly", () => {
    for (const f of v.fees) {
      expect(fee(BigInt(f.amount), { num: BigInt(f.num), den: BigInt(f.den) }, f.rate_bps).toString(), `${f.amount} at ${f.num} rate ${f.rate_bps}`).toBe(f.fee);
    }
  });

  it("is the same for YES at p and NO at 1 − p", () => {
    const p = 700_000_000_000n;
    const shares = 10_000_000n;
    const yes = fee((shares * p) / E12, { num: p, den: E12 }, 200);
    const no = fee((shares * (E12 - p)) / E12, { num: E12 - p, den: E12 }, 200);
    expect(yes).toBe(no);
  });
});

describe("exact LMSR (Q64.64 and I80F48 bits, as lmsr.rs)", () => {
  it("cost_q64, price_yes_q64 and price_yes match bit for bit", () => {
    for (const e of v.exact) {
      const s = { qYes: BigInt(e.q_yes), qNo: BigInt(e.q_no), b: BigInt(e.b) };
      expect(costQ64(s).toString()).toBe(e.cost_q64);
      expect(priceYesQ64(s).toString()).toBe(e.price_yes_q64);
      expect(priceYesFx(s).toString()).toBe(e.price_yes_bits);
    }
  });

  it("net_price_yes and side_price match bit for bit, YES and NO always summing to at most 1 for sellers", () => {
    for (const e of v.exact) {
      const s = { qYes: BigInt(e.q_yes), qNo: BigInt(e.q_no), b: BigInt(e.b) };
      for (const x of e.nets) {
        const p = netPriceYesFx(s, BigInt(x.d_net));
        expect(p.toString(), `d_net ${x.d_net}`).toBe(x.p_bits);
        expect(sidePrice(1n, p).num.toString()).toBe(x.side_up);
        expect(sidePrice(-1n, p).num.toString()).toBe(x.side_down);
        expect(sidePrice(1n, FX_ONE - p).num.toString()).toBe(x.no_up);
        expect(sidePrice(-1n, p).num + sidePrice(-1n, FX_ONE - p).num).toBeLessThanOrEqual(E12);
      }
    }
  });
});

describe("find_mask on many batches (ties, permutations, re-admission, random)", () => {
  for (const c of v.clearings) {
    it(`${c.name}: mask, prices and every fill match the program exactly`, () => {
      const state = { qYes: Number(c.q_yes), qNo: Number(c.q_no), b: Number(c.b) };
      const orders: PendingOrder[] = c.orders.map((o) => ({ side: o.side, isBuy: o.is_buy, shares: BigInt(o.shares), limit: BigInt(o.limit) }));
      const { mask, clearing } = findMask(state, orders, c.fee_bps);
      expect(mask).toBe(c.mask);
      expect(clearing.priceYes.num.toString()).toBe(c.price_yes_num);
      expect(clearing.priceNo.num.toString()).toBe(c.price_no_num);
      clearing.fills.forEach((f, i) => {
        expect(f.state === "filled" ? 1 : 2).toBe(c.fills[i].state);
        expect(f.amount.toString()).toBe(c.fills[i].amount);
        expect(f.fee.toString()).toBe(c.fills[i].fee);
      });
    });
  }

  it("arrival order never changes who fills or the price", () => {
    const by = (n: string) => v.clearings.find((c) => c.name === n)!;
    const filled = (n: string) => by(n).fills.filter((f) => f.state === 1).length;
    expect(filled("tie")).toBe(filled("tie_swapped"));
    expect(by("tie").price_yes_num).toBe(by("tie_swapped").price_yes_num);
    for (const n of ["mixed5_reversed", "mixed5_rotated"]) {
      expect(filled(n)).toBe(filled("mixed5"));
      expect(by(n).price_yes_num).toBe(by("mixed5").price_yes_num);
    }
  });

  it("an order that can never fill no longer pushes a victim out", () => {
    expect(v.clearings.find((c) => c.name === "readmit_victim")!.mask).toBe(0b10);
    expect(v.clearings.find((c) => c.name === "readmit_fillable")!.mask).toBe(0b010);
  });
});

describe("LMSR", () => {
  it("cost and price match the fixed-point program", () => {
    for (const c of v.costs) {
      const s = { qYes: Number(c.q_yes), qNo: Number(c.q_no), b: c.b };
      expect(Math.abs(cost(s) - c.cost)).toBeLessThan(1e-3);
      expect(Math.abs(priceYes(s) - c.price_yes)).toBeLessThan(1e-9);
    }
  });

  it("opening offsets and subsidy match", () => {
    for (const o of v.openings) {
      const got = opening(o.b, o.bps);
      expect(Math.abs(got.qYes - Number(o.q_yes))).toBeLessThanOrEqual(1);
      expect(Math.abs(got.qNo - Number(o.q_no))).toBeLessThanOrEqual(1);
      expect(Math.abs(got.subsidy - o.subsidy)).toBeLessThanOrEqual(1);
      // and the subsidy covers the worst case
      expect(got.subsidy).toBeGreaterThanOrEqual(worstCaseLoss(o.b, o.bps / 10_000));
    }
  });

  it("the Shapley split matches", () => {
    for (const x of v.splits) {
      const s = { qYes: Number(x.q_yes), qNo: Number(x.q_no), b: x.b };
      const sp = split(s, Number(x.d_yes), Number(x.d_no));
      expect(Math.abs(sp.yes - x.yes)).toBeLessThan(1e-3);
      expect(Math.abs(sp.no - x.no)).toBeLessThan(1e-3);
      expect(Math.abs(sp.priceYesAfter - x.price_yes_after)).toBeLessThan(1e-9);
      expect(Math.abs(sp.midPriceYes - x.mid_price_yes)).toBeLessThan(1e-9);
    }
  });

  it("rebuilds an equivalent state from the price alone", () => {
    const s = { qYes: Number(v.state_6200.q_yes), qNo: 0, b: v.state_6200.b };
    const r = stateFromPrice(s.b, priceYes(s));
    expect(Math.abs(split(r, 10_000_000, 0).yes - split(s, 10_000_000, 0).yes)).toBeLessThan(1e-3);
  });
});

describe("batch quotes", () => {
  const state = { qYes: Number(v.state_6200.q_yes), qNo: Number(v.state_6200.q_no), b: v.state_6200.b };
  const pending: PendingOrder[] = [
    { side: SIDE.yes, isBuy: true, shares: 10_000_000n, limit: 9_000_000n },
    { side: SIDE.no, isBuy: true, shares: 4_000_000n, limit: 2_000_000n },
    { side: SIDE.yes, isBuy: false, shares: 2_000_000n, limit: 1_000_000n },
  ];

  for (const q of v.quotes) {
    for (const mode of ["alone", "with_pending"] as const) {
      it(`${q.is_buy ? "buy" : "sell"} ${q.side === 1 ? "YES" : "NO"} ${q.shares} (${mode}) matches`, () => {
        const want = q[mode] as { amount: number; fee: number; avg_price: number; price_yes_after: number; suggested_limit: number } | null;
        const got = quote(state, mode === "alone" ? [] : pending, v.state_6200.fee_bps, q.side === 1 ? "yes" : "no", q.is_buy ? "buy" : "sell", BigInt(q.shares), q.slippage_bps);
        expect(want).not.toBeNull();
        expect(got).not.toBeNull();
        // Exact: the same integer and fixed-point arithmetic as the program.
        expect(Number(got!.amount)).toBe(want!.amount);
        expect(Number(got!.fee)).toBe(want!.fee);
        // The SDK's quote doesn't cap a buy's limit; the app caps it at shares + shares/50 + 1 (place_order refuses more).
        const cap = q.is_buy ? Number(maxBuyLimit(BigInt(q.shares))) : Infinity;
        expect(Number(got!.suggestedLimit)).toBe(Math.min(want!.suggested_limit, cap));
        expect(Math.abs(got!.priceYesAfter - want!.price_yes_after)).toBeLessThan(1e-12);
      });
    }
  }

  it("leaves out only the strictest order, as keepers do", () => {
    const orders: PendingOrder[] = [
      { side: SIDE.yes, isBuy: true, shares: 20_000_000n, limit: 20_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 20_000_000n, limit: 9_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 20_000_000n, limit: 20_000_000n },
    ];
    const { mask, clearing } = findMask({ qYes: 0, qNo: 0, b: 50_000_000 }, orders, 0);
    expect(mask).toBe(v.strict.mask);
    clearing.fills.forEach((f, i) => {
      expect(f.state === "filled" ? 1 : 2).toBe(v.strict.fills[i].state);
      expect(Number(f.amount)).toBe(v.strict.fills[i].amount);
    });
  });

  it("spends no more than the budget", () => {
    const q = sharesForBudget(state, pending, 100, "yes", 10_000_000n, 0)!;
    expect(q.amount + q.fee).toBeLessThanOrEqual(10_000_000n);
    const more = quote(state, pending, 100, "yes", "buy", q.shares + 2n, 0)!;
    expect(more.amount + more.fee).toBeGreaterThan(10_000_000n);
  });

  it("drops the fewest strictest orders per group, across groups, as the program does", () => {
    const mixed: PendingOrder[] = [
      { side: SIDE.yes, isBuy: true, shares: 30_000_000n, limit: 30_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 30_000_000n, limit: 8_000_000n },
      { side: SIDE.no, isBuy: false, shares: 10_000_000n, limit: 9_000_000n },
      { side: SIDE.yes, isBuy: true, shares: 25_000_000n, limit: 9_000_000n },
      { side: SIDE.no, isBuy: true, shares: 12_000_000n, limit: 12_000_000n },
      { side: SIDE.no, isBuy: false, shares: 5_000_000n, limit: 0n },
    ];
    const { mask, clearing } = findMask(state, mixed, v.state_6200.fee_bps);
    expect(mask).toBe(v.mixed.mask);
    clearing.fills.forEach((f, i) => {
      expect(f.state === "filled" ? 1 : 2).toBe(v.mixed.fills[i].state);
      expect(Number(f.amount)).toBe(v.mixed.fills[i].amount);
      expect(Number(f.fee)).toBe(v.mixed.fills[i].fee);
    });
  });

  it("budget buys leave slippage headroom and use the whole budget as the limit", () => {
    const pendings = [[], pending, pending];
    v.budgets.forEach((b, i) => {
      const q = sharesForBudget(state, pendings[i], v.state_6200.fee_bps, b.side === 1 ? "yes" : "no", BigInt(b.budget), b.slippage_bps)!;
      expect(q.suggestedLimit).toBe(BigInt(b.budget));
      // Same size as the Rust bisection, exactly.
      expect(Number(q.shares)).toBe(b.shares);
      expect(Number(q.amount + q.fee)).toBeLessThanOrEqual(Math.floor((b.budget * 10_000) / (10_000 + b.slippage_bps)));
    });
  });

  it("never quotes an order above the size cap; a big budget buys at most the cap", () => {
    expect(quote(state, [], v.state_6200.fee_bps, "yes", "buy", MAX_ORDER_SHARES + 1n, 0)).toBeNull();
    const q = sharesForBudget(state, [], v.state_6200.fee_bps, "yes", 5_000_000_000n, 50)!;
    expect(q.shares).toBe(MAX_ORDER_SHARES);
  });

  it("returns no quote when the open batch already holds 32 orders", () => {
    const one: PendingOrder = { side: SIDE.yes, isBuy: true, shares: 1_000_000n, limit: 1_000_000n };
    expect(quote(state, Array(31).fill(one), v.state_6200.fee_bps, "yes", "buy", 1_000_000n, 0) !== null).toBe(v.quote_31_pending_ok);
    expect(quote(state, Array(32).fill(one), 100, "yes", "buy", 1_000_000n, 0)).toBeNull();
  });
});

describe("create_market through the app's Anchor coder", () => {
  // The app hashes a spec with encodeEventSpec but sends it through the Anchor
  // coder (createMarketArgs): both must give the bytes the Rust SDK sends.
  it("encodes every spec and its params as the Rust SDK does", () => {
    const program = newProgram(new Connection("http://127.0.0.1:9"));
    const creates = v.wire.instructions.filter((x) => x.name === "create_market");
    expect(creates.length).toBe(Object.keys(v.events).length);
    for (const x of creates) {
      const a = x.args as { case: string; event_id: string; params: Record<string, string | number> };
      const spec = specs[a.case];
      const p = a.params;
      // The form's witness fee: createMarketArgs drops it for markets that have no witnesses to pay.
      const params: CreateParams = {
        b: BigInt(p.b),
        initialPriceBps: Number(p.initial_price_bps),
        feeBps: Number(p.fee_bps),
        batchSlots: Number(p.batch_slots),
        challengeSlots: Number(p.challenge_slots),
        keeperBounty: BigInt(p.keeper_bounty),
        maxVault: BigInt(p.max_vault),
        witnessFee: 1_000_000n,
        clearReward: BigInt(p.clear_reward),
        clearReserve: BigInt(p.clear_reserve),
        orderFee: BigInt(p.order_fee),
      };
      expect(eventIdHex(spec), a.case).toBe(a.event_id);
      if (spec.rule.kind === "token_balance") {
        expect(() => createMarketArgs(spec, params)).toThrow(/retired/);
        continue;
      }
      const data = program.coder.instruction.encode("createMarket", { eventId: Array.from(hexToBytes(a.event_id)), ...createMarketArgs(spec, params) });
      expect(bytesToHex(new Uint8Array(data)), a.case).toBe(x.data);
    }
  });
});
