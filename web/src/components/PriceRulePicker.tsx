import { ArrowsDownUp, Check, Crosshair, TrendUp } from "@phosphor-icons/react";
import { ReactNode, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { FEEDS, FeedInfo } from "../lib/constants";
import { useLoad } from "../lib/data";
import type { Cmp, PythRuleSpec } from "../lib/eventspec";
import { shortAddr } from "../lib/format";
import { DEFAULT_MAX_CONF_BPS, MAX_PRICE_GAP_BPS, MIN_DAILY_VOLUME_USD, MIN_PRICE_DELAY_SECS, priceForPeople, priceInExpo, usdWhole } from "../lib/price";
import { priceSteps } from "../lib/pickers";
import { CMP_WORDS, defaultThreshold, faultTolerance, MAX_WITNESSES, validThresholds } from "../lib/webproof";
import { ExplorerLink } from "./bits";
import { sol } from "./WebProof";

/** What the picker hands the create page: the price rule, or why it isn't one yet. */
export interface PricePick {
  rule: PythRuleSpec | null;
  error: string | null;
}

type TestKind = "level" | "move" | "range";

/** The main choices: a dollar level (the default) or a range. A move from the opening price is offered below them. */
const TEST_KINDS: Array<[TestKind, string, string, ReactNode]> = [
  ["level", "Above or below a price", "The closing price against a dollar level you set.", <Crosshair size={18} key="l" />],
  ["range", "Within a range", "At least the low and below the high at close.", <ArrowsDownUp size={18} key="r" />],
];

const LEVEL_CMPS: Cmp[] = ["gte", "gt", "lte", "lt"];
/** Pyth keeps these feeds' accounts fresh on devnet; a price market needs a fresh opening reading. */
const OFFERED: FeedInfo[] = FEEDS.filter((f) => f.liveOnDevnet);
const EXPO = -8;
/**
 * The limits every price market made here asks for: Pyth's confidence within
 * 1%, and the program's shortest reading window (create_market refuses less
 * as BadRule).
 */
/**
 * The readings window: 120 s, like the gateway and CLI, not the program's 90 s
 * minimum. The third reading (close + 60 s) must be published inside it, and
 * devnet's SOL/USD feed is pushed only about every 31 s, so 90 s left too little room.
 */
export const DEFAULT_PRICE_DELAY_SECS = Math.max(MIN_PRICE_DELAY_SECS, 120);
export const PRICE_RULE_LIMITS = { maxConfBps: DEFAULT_MAX_CONF_BPS, maxDelaySecs: DEFAULT_PRICE_DELAY_SECS } as const;

/** "5" or "2.5" percent as basis points (at most two decimals), or null. */
function percentBps(text: string): number | null {
  const v = priceInExpo(text, -2);
  return v === null ? null : Number(v);
}

export function PriceRulePicker({ onChange }: { onChange: (p: PricePick) => void }) {
  const [feedSymbol, setFeedSymbol] = useState(OFFERED[0]?.symbol ?? "SOL/USD");
  const [testKind, setTestKind] = useState<TestKind>("level");
  const [cmp, setCmp] = useState<Cmp>("gte");
  const [level, setLevel] = useState("");
  const [direction, setDirection] = useState<"up" | "down">("up");
  const [percent, setPercent] = useState("5");
  const [low, setLow] = useState("");
  const [high, setHigh] = useState("");
  const [picked, setPicked] = useState<string[] | null>(null);
  const [threshold, setThreshold] = useState<number | null>(null);

  const feed = OFFERED.find((f) => f.symbol === feedSymbol) ?? OFFERED[0];
  const feeds = useLoad((s) => s.feeds(), [], { refreshMs: 3000 });
  const live = feeds.data?.find((f) => f.symbol === feed.symbol);
  const now = live?.price;

  // Round levels around the live price, offered as one-click choices.
  const steps = useMemo(() => (now === undefined ? [] : priceSteps(now)), [now]);
  // Start the inputs near the live price once it is known: the first step above it, and a range around it.
  useEffect(() => {
    if (steps.length < 6) return;
    if (level === "") setLevel(steps[3]);
    if (low === "") setLow(steps[2]);
    if (high === "") setHigh(steps[4]);
  }, [steps, level, low, high]);

  const registry = useLoad((s) => s.witnesses(), [], { refreshMs: 60_000 });
  const active = useMemo(() => (registry.data ?? []).filter((w) => w.active), [registry.data]);
  // Default: the first four active witnesses (by registration), which tolerates one faulty.
  const chosen = useMemo(() => picked ?? active.slice(0, 4).map((w) => w.address), [picked, active]);
  const n = chosen.length;
  const valid = validThresholds(n);
  const k = threshold !== null && valid.includes(threshold) ? threshold : (defaultThreshold(n) ?? n);
  const f = faultTolerance(n, k);

  const pick = useMemo((): PricePick => {
    if (!feed) return { rule: null, error: "No price feed is available here." };
    let test: PythRuleSpec["test"];
    if (testKind === "level") {
      const v = priceInExpo(level, EXPO);
      if (v === null || v <= 0n) return { rule: null, error: "Write the price as a number, like 150 or 149.5." };
      test = { type: "level", cmp, level: v };
    } else if (testKind === "move") {
      const bps = percentBps(percent);
      if (bps === null || bps <= 0) return { rule: null, error: "Write the move as a percentage above 0, like 5 or 2.5." };
      if (direction === "down" && bps > 9_999) return { rule: null, error: "A fall has to be less than 100%." };
      if (direction === "up" && bps > 100_000) return { rule: null, error: "A rise can be at most 1,000%." };
      test = { type: "move", bps: direction === "up" ? bps : -bps };
    } else {
      const lo = priceInExpo(low, EXPO);
      const hi = priceInExpo(high, EXPO);
      if (lo === null || hi === null) return { rule: null, error: "Write both ends of the range as numbers, like 140 and 160." };
      if (lo >= hi) return { rule: null, error: "The low end must be below the high end." };
      test = { type: "range", low: lo, high: hi };
    }
    if (n === 0) return { rule: null, error: "Pick at least one witness to check the token before the market opens." };
    return {
      rule: { kind: "pyth_price", feedId: feed.feedIdHex, expo: feed.expo, mint: feed.mint, test, ...PRICE_RULE_LIMITS, witnesses: chosen, threshold: k },
      error: null,
    };
  }, [feed, testKind, cmp, level, direction, percent, low, high, n, k, chosen]);

  useEffect(() => onChange(pick), [pick, onChange]);

  function toggle(address: string) {
    const next = chosen.includes(address) ? chosen.filter((a) => a !== address) : [...chosen, address];
    setPicked(next.slice(0, MAX_WITNESSES));
  }

  const choice = (on: boolean) => ({
    borderColor: on ? "var(--p-accent)" : "var(--line)",
    background: on ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent",
  });

  return (
    <div className="grid gap-5">
      <div className="grid gap-3 sm:grid-cols-2" role="radiogroup" aria-label="Price feed">
        {OFFERED.map((x) => {
          const on = x.symbol === feed.symbol;
          const p = feeds.data?.find((y) => y.symbol === x.symbol)?.price;
          return (
            <button key={x.symbol} type="button" role="radio" aria-checked={on} onClick={() => setFeedSymbol(x.symbol)} className="rounded-lg border p-4 text-left transition-colors" style={choice(on)}>
              <span className="flex items-baseline justify-between gap-3">
                <span className="text-[17px]" style={{ color: on ? "var(--p-accent)" : undefined }}>
                  {x.symbol}
                </span>
                <span className="num text-[20px]">{p !== undefined ? `$${p.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}` : "…"}</span>
              </span>
              <span className="mt-1 block text-[13px] text-muted">{x.token}</span>
            </button>
          );
        })}
      </div>
      <p className="text-[13px] text-muted">
        The token on Solana: <ExplorerLink id={feed.mint}>{shortAddr(feed.mint)}</ExplorerLink>. Prices come from Pyth, verified on Solana by Pyth's receiver program. These are the feeds Pyth
        keeps fresh on devnet.
      </p>

      <div role="radiogroup" aria-label="What the market asks">
        <div className="grid gap-3 sm:grid-cols-2">
          {TEST_KINDS.map(([t, title, hint, icon]) => {
            const on = testKind === t;
            return (
              <button key={t} type="button" role="radio" aria-checked={on} onClick={() => setTestKind(t)} className="rounded-lg border p-3.5 text-left transition-colors" style={choice(on)}>
                <span className="flex items-center gap-2 text-[16px]" style={{ color: on ? "var(--p-accent)" : undefined }}>
                  {icon} {title}
                </span>
                <span className="mt-1 block text-[13px] leading-snug text-soft">{hint}</span>
              </button>
            );
          })}
        </div>
        <button
          type="button"
          role="radio"
          aria-checked={testKind === "move"}
          onClick={() => setTestKind("move")}
          className="mt-2 flex w-full items-center gap-2 rounded-md border px-3.5 py-2.5 text-left text-[14px] text-soft transition-colors"
          style={choice(testKind === "move")}
          data-testid="price-kind-move"
        >
          <TrendUp size={16} aria-hidden style={{ color: testKind === "move" ? "var(--p-accent)" : undefined }} />
          <span>
            <span style={{ color: testKind === "move" ? "var(--p-accent)" : "var(--p-ink)" }}>Or a move from the price when trading opens</span>
            <span className="text-muted">: at least a set percentage up or down.</span>
          </span>
        </button>
      </div>

      {testKind === "level" && (
        <div className="grid gap-4 sm:grid-cols-2">
          <div className="field">
            <label htmlFor="cmp">YES if {feed.symbol} is</label>
            <select id="cmp" className="input" value={cmp} onChange={(e) => setCmp(e.target.value as Cmp)}>
              {LEVEL_CMPS.map((c) => (
                <option key={c} value={c}>
                  {CMP_WORDS[c]}
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <label htmlFor="price">Price in US dollars</label>
            <input id="price" className="input input--num" inputMode="decimal" value={level} onChange={(e) => setLevel(e.target.value)} />
            {now !== undefined && <span className="field__hint">Now {priceForPeople(now.toFixed(8), "USD")} on Pyth.</span>}
          </div>
          {steps.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5 sm:col-span-2" role="group" aria-label="Prices near the current price" data-testid="price-steps">
              {steps.map((v) => {
                const on = priceInExpo(level, EXPO) === priceInExpo(v, EXPO);
                return (
                  <button
                    key={v}
                    type="button"
                    aria-pressed={on}
                    onClick={() => setLevel(v)}
                    className="num h-8 rounded-sm border px-2.5 text-[13px] transition-colors"
                    style={{ borderColor: on ? "var(--p-accent)" : "var(--line)", color: on ? "var(--p-accent)" : undefined }}
                  >
                    {priceForPeople(v, "USD", null)}
                  </button>
                );
              })}
            </div>
          )}
        </div>
      )}
      {testKind === "move" && (
        <div className="grid gap-4 sm:grid-cols-2">
          <div className="field">
            <label htmlFor="dir">YES if at close it is</label>
            <select id="dir" className="input" value={direction} onChange={(e) => setDirection(e.target.value as "up" | "down")}>
              <option value="up">up from its price when trading opens</option>
              <option value="down">down from its price when trading opens</option>
            </select>
          </div>
          <div className="field">
            <label htmlFor="pct">By at least (%)</label>
            <input id="pct" className="input input--num" inputMode="decimal" value={percent} onChange={(e) => setPercent(e.target.value)} />
            <span className="field__hint">Measured from the verified Pyth price recorded just before trading starts; the market's question then names the dollar level.</span>
          </div>
        </div>
      )}
      {testKind === "range" && (
        <div className="grid gap-4 sm:grid-cols-2">
          <div className="field">
            <label htmlFor="low">At least (US dollars)</label>
            <input id="low" className="input input--num" inputMode="decimal" value={low} onChange={(e) => setLow(e.target.value)} />
          </div>
          <div className="field">
            <label htmlFor="high">And below (US dollars)</label>
            <input id="high" className="input input--num" inputMode="decimal" value={high} onChange={(e) => setHigh(e.target.value)} />
          </div>
        </div>
      )}

      <div>
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <p className="text-[14px] font-medium text-soft">Witnesses for the opening checks</p>
          <Link to="/witnesses" className="link text-[13px]">
            The registry
          </Link>
        </div>
        <p className="mt-1 text-[13px] text-muted">
          Before trading starts, {k} of them must each show from one source (CoinGecko, or GeckoTerminal when CoinGecko can't be read) that the token traded at least {usdWhole(MIN_DAILY_VOLUME_USD)} in the last day, and that its price is within{" "}
          {MAX_PRICE_GAP_BPS / 100}% of Pyth's. They don't decide the outcome: Pyth's price at close does. Pick up to {MAX_WITNESSES}.
        </p>
        {registry.error && !registry.data ? (
          <p className="mt-3 text-[14px]" style={{ color: "var(--no)" }}>
            {registry.error}
          </p>
        ) : !registry.data ? (
          <p className="mt-3 text-[14px] text-muted">Loading the registry…</p>
        ) : (
          <ul className="mt-3 grid grid-cols-1 gap-2">
            {active.map((w) => {
              const on = chosen.includes(w.address);
              return (
                <li key={w.address}>
                  <button
                    type="button"
                    role="checkbox"
                    aria-checked={on}
                    onClick={() => toggle(w.address)}
                    disabled={!on && n >= MAX_WITNESSES}
                    className="flex w-full items-center gap-3 rounded-md border px-3 py-2.5 text-left transition-colors disabled:opacity-50"
                    style={{ borderColor: on ? "var(--p-accent)" : "var(--line)", background: on ? "color-mix(in oklab, var(--p-accent) 6%, transparent)" : "transparent" }}
                  >
                    <span
                      className="grid h-5 w-5 shrink-0 place-items-center rounded-sm border"
                      style={{ borderColor: on ? "var(--p-accent)" : "var(--line-strong)", background: on ? "var(--p-accent)" : "transparent", color: "var(--p-bg)" }}
                      aria-hidden
                    >
                      {on && <Check size={13} weight="bold" />}
                    </span>
                    <span className="min-w-0 flex-1">
                      <span className="block text-[15px]">{w.name || "Unnamed"}</span>
                      <span className="num block truncate text-[12px] text-muted">{w.address}</span>
                    </span>
                    <span className="num shrink-0 text-right text-[13px] text-soft">
                      {sol(w.stake)} SOL
                      <span className="block text-muted">{w.attestations} proofs</span>
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
        {n > 0 && (
          <div className="field mt-4 max-w-[320px]">
            <label htmlFor="pthreshold">Readings needed for each check</label>
            <select id="pthreshold" className="input" value={k} onChange={(e) => setThreshold(Number(e.target.value))}>
              {valid.map((t) => (
                <option key={t} value={t}>
                  {t} of {n}, tolerates {faultTolerance(n, t)} faulty
                </option>
              ))}
            </select>
            <span className="field__hint">
              {f === 0 ? `All ${n} must answer, so one witness that is down holds up the opening.` : `Opens even if ${f} witness${f === 1 ? " is" : "es are"} down or wrong.`} n ≥ 3f + 1.
            </span>
          </div>
        )}
      </div>
    </div>
  );
}
