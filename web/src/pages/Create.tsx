import { ChartLineUp, Coins, Globe, Wallet } from "@phosphor-icons/react";
import { PublicKey } from "@solana/web3.js";
import { ReactNode, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { Hint } from "../components/bits";
import { FinalityTimer, useTx } from "../components/tx";
import type { CreateParams } from "../lib/actions";
import { config } from "../lib/config";
import { FEEDS } from "../lib/constants";
import { useData, useLoad } from "../lib/data";
import { WebRulePicker, WebPick } from "../components/WebRulePicker";
import { feePerShare } from "../lib/clearing";
import { Cmp, eventIdHex, EventSpec, hexToBytes } from "../lib/eventspec";
import { duration, fmtScaled, parseAmount, pct, slotsToSeconds, usd } from "../lib/format";
import { worstCaseLoss } from "../lib/lmsr";
import { marketPda } from "../lib/pda";
import { headline, ruleSymbolic, ruleText } from "../lib/render";
import type { MarketView, RuleKind, RuleView } from "../lib/types";
import { MAX_FEE_RATE_BPS, MIN_WEB_CHALLENGE_SLOTS, webRuleProblem, webRuleView } from "../lib/webproof";

type CreateKind = Exclude<RuleKind, "question">;

const KINDS: Array<[CreateKind, string, string, ReactNode]> = [
  ["pyth_price", "Price", "SOL/USD above or below a price at a set time, from Pyth.", <ChartLineUp size={22} key="p" />],
  ["web_proof", "Web proof", "A game result, a weather reading or a public figure, read from the web by registered witnesses.", <Globe size={22} key="g" />],
  ["token_balance", "Wallet balance", "Whether a token account holds an amount, like a fundraising goal.", <Wallet size={22} key="w" />],
  ["token_supply", "Token supply", "Whether a token's total supply reaches an amount.", <Coins size={22} key="c" />],
];

const CMPS: Array<[Cmp, string]> = [
  ["gte", "at or above"],
  ["gt", "above"],
  ["lte", "at or below"],
  ["lt", "below"],
];

function Step({ n, title, children }: { n: number; title: string; children: ReactNode }) {
  return (
    <section className="card p-5 sm:p-6">
      <h2 className="flex items-center gap-3 text-[22px]">
        <span className="num grid h-7 w-7 place-items-center rounded-sm text-[14px]" style={{ background: "rgb(255 255 255 / .08)" }}>
          {n}
        </span>
        {title}
      </h2>
      <div className="mt-5 grid grid-cols-1 gap-5">{children}</div>
    </section>
  );
}

function defaultClose(): string {
  const d = new Date(Date.now() + 3 * 86_400_000);
  d.setUTCHours(21, 0, 0, 0);
  return d.toISOString().slice(0, 16);
}

function isKey(s: string): boolean {
  try {
    return new PublicKey(s.trim()).toBase58().length > 30;
  } catch {
    return false;
  }
}

export function CreatePage() {
  const { chain, kind: sourceKind } = useData();
  const { run, progress, busy, actor } = useTx();
  const [kind, setKind] = useState<CreateKind>("pyth_price");
  const [cmp, setCmp] = useState<Cmp>("gte");
  const [price, setPrice] = useState("150");
  const [target, setTarget] = useState("");
  const [amount, setAmount] = useState("10000");
  const [decimals, setDecimals] = useState<number | null>(6);
  const [web, setWeb] = useState<WebPick | null>(null);
  const [close, setClose] = useState(defaultClose);
  const [openBps, setOpenBps] = useState(5000);
  const [liquidity, setLiquidity] = useState("100");
  const [feeRate, setFeeRate] = useState("0.02");
  const [batchSlots, setBatchSlots] = useState(10);
  const [created, setCreated] = useState<string | null>(null);

  const feeds = useLoad((s) => s.feeds(), [], { refreshMs: 3000 });
  const sol = feeds.data?.find((f) => f.symbol === "SOL/USD");

  // Detect the decimals of the token behind a balance or supply rule.
  useEffect(() => {
    if (kind !== "token_balance" && kind !== "token_supply") return;
    if (!isKey(target) || sourceKind === "mock") return;
    let alive = true;
    (async () => {
      try {
        const info = await chain.connection.getAccountInfo(new PublicKey(target.trim()));
        if (!info) return alive && setDecimals(null);
        let mintData = info.data;
        if (kind === "token_balance") {
          const mint = new PublicKey(info.data.subarray(0, 32));
          const mi = await chain.connection.getAccountInfo(mint);
          if (!mi) return;
          mintData = mi.data;
        }
        if (alive && mintData.length > 44) setDecimals(mintData[44]);
      } catch {
        if (alive) setDecimals(null);
      }
    })();
    return () => {
      alive = false;
    };
  }, [kind, target, chain, sourceKind]);

  const closeTs = Math.floor(new Date(`${close}:00Z`).getTime() / 1000);
  const sol0 = FEEDS[0];
  const b = parseAmount(liquidity) ?? 0n;
  const isWeb = kind === "web_proof";
  const challengeSlots = isWeb ? MIN_WEB_CHALLENGE_SLOTS : 150;
  const keeperBounty = 2_000_000n;
  const rate = Number(feeRate);
  const feeBps = Math.round(rate * 10_000);
  const feeError = !/^\s*\d*\.?\d+\s*$/.test(feeRate) || !Number.isFinite(rate) || feeBps < 0 || feeBps > MAX_FEE_RATE_BPS ? "The fee rate is 0 to 0.07." : null;

  const built = useMemo((): { spec: EventSpec; rule: RuleView; error: string | null } | null => {
    let error: string | null = null;
    if (!Number.isFinite(closeTs)) return null;
    if (closeTs < Date.now() / 1000 + 120) error = "Pick a close time at least a few minutes from now.";
    if (kind === "pyth_price") {
      const p = parseAmount(price, 8);
      if (!p || p <= 0n) return { spec: null as never, rule: {}, error: "Write the price as a number, like 150 or 149.5." };
      const rule: RuleView = { feed_id: sol0.feedIdHex, feed_symbol: "SOL/USD", feed_account: sol0.account, cmp, threshold: Number(p), expo: -8, threshold_display: fmtScaled(p, -8), max_conf_bps: 100, max_delay_secs: 60 };
      return { spec: { version: 1, closeTs, rule: { kind, feedId: sol0.feedIdHex, cmp, threshold: p, expo: -8, maxConfBps: 100, maxDelaySecs: 60 } }, rule, error };
    }
    if (kind === "token_balance" || kind === "token_supply") {
      if (!isKey(target)) return { spec: null as never, rule: {}, error: kind === "token_balance" ? "Paste the token account's address." : "Paste the token mint's address." };
      const dec = decimals ?? 0;
      const t = parseAmount(amount, dec);
      if (t === null) return { spec: null as never, rule: {}, error: "Write the amount as a number." };
      const addr = target.trim();
      const rule: RuleView = kind === "token_balance" ? { account: addr, cmp, threshold: Number(t) } : { mint: addr, cmp, threshold: Number(t) };
      if (decimals !== null) rule.token_decimals = decimals;
      const spec: EventSpec =
        kind === "token_balance" ? { version: 1, closeTs, rule: { kind, account: addr, cmp, threshold: t } } : { version: 1, closeTs, rule: { kind, mint: addr, cmp, threshold: t } };
      return { spec, rule, error };
    }
    // Web proof: the template (or the advanced editor) plus the chosen witnesses.
    if (!web) return null;
    if (web.error) return { spec: null as never, rule: {}, error: web.error };
    const d = web.draft;
    const spec: EventSpec = {
      version: 1,
      closeTs,
      rule: { kind: "web_proof", url: d.url, check: d.check, witnesses: web.witnesses, threshold: web.threshold, maxAgeSecs: d.maxAgeSecs, graceSecs: d.graceSecs, mode: d.mode },
    };
    const problem = spec.rule.kind === "web_proof" ? webRuleProblem(spec.rule) : null;
    const rule = webRuleView({ url: d.url, check: d.check, witnesses: web.witnesses, threshold: web.threshold, max_age_secs: d.maxAgeSecs, grace_secs: d.graceSecs, mode: d.mode }) as unknown as RuleView;
    return { spec, rule, error: problem ?? error };
  }, [kind, price, cmp, target, amount, decimals, web, closeTs, sol0]);

  const p = openBps / 10_000;
  const worst = worstCaseLoss(Number(b), p);
  const subsidy = Math.ceil(worst) + 2;
  const maxVault = 0n;
  const liquidityError = b < 1_000n ? "Liquidity must be at least 0.001 USDC." : b > 1_000_000_000_000_000n ? "Liquidity can be at most 1,000,000,000 USDC." : null;
  const error = built?.error ?? liquidityError ?? feeError;
  const preview: Pick<MarketView, "rule_kind" | "rule" | "close_ts"> | null = built && !built.error ? { rule_kind: kind, rule: built.rule, close_ts: closeTs } : null;
  const eid = built && !built.error ? eventIdHex(built.spec) : null;
  const marketAddr = eid && actor.address ? marketPda(hexToBytes(eid), new PublicKey(actor.address)).toBase58() : null;

  async function create() {
    if (!built || error) return;
    if (!actor.address) return actor.connect();
    const params: CreateParams = { b, initialPriceBps: openBps, feeBps, batchSlots, challengeSlots, keeperBounty, maxVault };
    const collateralMint = config.collateralMint ?? "";
    if (!collateralMint && sourceKind !== "mock") {
      return;
    }
    const r = await run({ type: "create", creator: actor.address, spec: built.spec, params, collateralMint }, { success: "Market created and funded" });
    if (r) setCreated((r.extra?.market as string) ?? marketAddr);
  }

  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[760px]">
        <h1 className="text-[40px] leading-[1.05] sm:text-[56px]">Create a prediction market</h1>
        <p className="mt-4 text-[18px] text-soft">
          Pick what decides it, fund the market maker, sign twice. The title and the rule are written from your choices, so the market can only ever mean what its code checks.
        </p>
      </header>

      <div className="mt-10 grid items-start gap-6 lg:grid-cols-12">
        <div className="grid min-w-0 grid-cols-1 gap-6 lg:col-span-7">
          <Step n={1} title="What decides the market">
            <div className="grid gap-3 sm:grid-cols-2">
              {KINDS.map(([k, title, hint, icon]) => (
                <button
                  key={k}
                  type="button"
                  aria-pressed={kind === k}
                  onClick={() => {
                    setKind(k);
                    setCmp("gte");
                  }}
                  className="rounded-lg border p-4 text-left transition-colors"
                  style={{ borderColor: kind === k ? "var(--p-accent)" : "var(--line)", background: kind === k ? "color-mix(in oklab, var(--p-accent) 8%, transparent)" : "transparent" }}
                >
                  <span className="flex items-center gap-2 text-[17px]" style={{ color: kind === k ? "var(--p-accent)" : undefined }}>
                    {icon} {title}
                  </span>
                  <span className="mt-1 block text-[14px] text-soft">{hint}</span>
                </button>
              ))}
            </div>
          </Step>

          <Step n={2} title="The rule">
            {kind === "pyth_price" && (
              <>
                <div className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-line p-4">
                  <div>
                    <p className="label">SOL/USD now, from Pyth</p>
                    <p className="num mt-1 text-[26px]">{sol ? `$${sol.price.toFixed(2)}` : "…"}</p>
                  </div>
                  <p className="max-w-[300px] text-[14px] text-muted">SOL/USD is the feed Pyth keeps updated on devnet. Its readings are verified on Solana by Pyth's receiver program.</p>
                </div>
                <div className="grid gap-4 sm:grid-cols-2">
                  <div className="field">
                    <label htmlFor="cmp">YES if SOL/USD is</label>
                    <select id="cmp" className="input" value={cmp} onChange={(e) => setCmp(e.target.value as Cmp)}>
                      {CMPS.map(([v, l]) => (
                        <option key={v} value={v}>
                          {l}
                        </option>
                      ))}
                    </select>
                  </div>
                  <div className="field">
                    <label htmlFor="price">Price in US dollars</label>
                    <input id="price" className="input input--num" inputMode="decimal" value={price} onChange={(e) => setPrice(e.target.value)} />
                  </div>
                </div>
              </>
            )}
            {(kind === "token_balance" || kind === "token_supply") && (
              <>
                <div className="field">
                  <label htmlFor="target">{kind === "token_balance" ? "Token account address" : "Token mint address"}</label>
                  <input id="target" className="input input--num text-[15px]" spellCheck={false} value={target} onChange={(e) => setTarget(e.target.value)} />
                  <span className="field__hint">
                    {kind === "token_balance"
                      ? "The account that holds the tokens (not the owner's wallet). For a USDC fundraiser, the wallet's USDC account."
                      : "The token's mint."}
                    {isKey(target) && decimals !== null && ` Detected ${decimals} decimals.`}
                  </span>
                </div>
                <div className="grid gap-4 sm:grid-cols-2">
                  <div className="field">
                    <label htmlFor="cmp2">YES if it {kind === "token_balance" ? "holds" : "has"}</label>
                    <select id="cmp2" className="input" value={cmp} onChange={(e) => setCmp(e.target.value as Cmp)}>
                      <option value="gte">at least</option>
                      <option value="gt">more than</option>
                      <option value="lte">at most</option>
                      <option value="lt">less than</option>
                    </select>
                  </div>
                  <div className="field">
                    <label htmlFor="amount">Amount in whole tokens</label>
                    <input id="amount" className="input input--num" inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} />
                  </div>
                </div>
              </>
            )}
            {isWeb && <WebRulePicker onChange={setWeb} />}
            <div className="field">
              <label htmlFor="close">Close time (UTC)</label>
              <input id="close" type="datetime-local" className="input input--num" value={close} onChange={(e) => setClose(e.target.value)} />
              {isWeb && web && (
                <span className="field__hint">
                  {web.draft.mode === "final_result"
                    ? "The latest moment trading can run. Pick a time after the result is published: the first evidence stops trading early, and evidence can still arrive during the grace period after close."
                    : "The deadline: YES needs a reading fetched before it."}
                </span>
              )}
            </div>
          </Step>

          <Step n={3} title="Opening price and liquidity">
            <div className="field">
              <label htmlFor="open" className="flex items-center justify-between">
                <span>Opening chance of YES</span>
                <span className="num text-ink">{pct(p)}</span>
              </label>
              <input id="open" type="range" min={100} max={9900} step={100} value={openBps} onChange={(e) => setOpenBps(Number(e.target.value))} />
              <span className="field__hint">Where trading starts. The further from 50%, the less you can lose if the crowd moves it back.</span>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <div className="field">
                <label htmlFor="b" className="flex items-center gap-1">
                  Liquidity (USDC)
                  <Hint>The market maker's depth, b. With b = 100, buying about 10 USDC of YES at 50% moves the price about 5 points.</Hint>
                </label>
                <input id="b" className="input input--num" inputMode="decimal" value={liquidity} onChange={(e) => setLiquidity(e.target.value)} />
              </div>
              <div className="field">
                <label htmlFor="fee" className="flex items-center gap-1">
                  Fee rate
                  <Hint>Each fill pays rate × shares × p × (1 − p): largest at 50/50 and shrinking toward certainty, the same for YES at p as for NO at 1 − p. At most 0.07.</Hint>
                </label>
                <input id="fee" className="input input--num" inputMode="decimal" value={feeRate} onChange={(e) => setFeeRate(e.target.value)} aria-invalid={!!feeError} />
                <span className="field__hint">
                  {feeError ?? `Fee at 50¢: ${(feePerShare(0.5, feeBps) * 100).toFixed(feeBps % 4 ? 3 : 2).replace(/0+$/, "").replace(/\.$/, "")}¢ per share. You keep 80%; the keeper that clears a batch gets 20%.`}
                </span>
              </div>
            </div>
            <div className="field">
              <label htmlFor="batch">Batch length</label>
              <select id="batch" className="input" value={batchSlots} onChange={(e) => setBatchSlots(Number(e.target.value))}>
                {[5, 10, 25, 50, 150].map((s) => (
                  <option key={s} value={s}>
                    {s} slots, about {duration(slotsToSeconds(s))}
                  </option>
                ))}
              </select>
              <span className="field__hint">How long each batch collects orders before they all fill at one price.</span>
            </div>
          </Step>
        </div>

        <aside className="min-w-0 lg:col-span-5">
          <section className="card p-5 sm:p-6" aria-labelledby="preview">
            <h2 id="preview" className="text-[22px]">
              Your market
            </h2>
            <p className="mt-4 text-[22px] leading-snug">{preview ? headline(preview) : <span className="text-muted">Fill in the rule to see it.</span>}</p>
            {preview && <p className="mt-3 text-[14px] leading-relaxed text-soft [overflow-wrap:anywhere]">{ruleText(kind, preview.rule, closeTs)}</p>}
            {preview && (
              <details className="mt-3">
                <summary className="cursor-pointer text-[14px] text-muted">Rules as code</summary>
                <pre className="code mt-2 text-[12px]">{ruleSymbolic(kind, preview.rule, closeTs, Math.floor(Date.now() / 1000))}</pre>
              </details>
            )}

            <dl className="mt-6 grid gap-2 border-t border-line pt-4 text-[15px]">
              <div className="flex justify-between">
                <dt className="flex items-center gap-1 text-soft">
                  Most you can lose
                  <Hint>b · ln(1 / min(p, 1 − p)): the market maker's worst case, deposited up front. Whatever traders do, you never owe more.</Hint>
                </dt>
                <dd className="num m-0">{usd(worst)} USDC</dd>
              </div>
              <div className="flex justify-between">
                <dt className="text-soft">Keeper bounty</dt>
                <dd className="num m-0">{usd(keeperBounty)} USDC</dd>
              </div>
              <div className="flex justify-between border-t border-line pt-2">
                <dt>You deposit</dt>
                <dd className="num m-0 text-[18px]" style={{ color: "var(--p-accent)" }}>
                  {usd(subsidy + Number(keeperBounty))} USDC
                </dd>
              </div>
              <p className="text-[13px] text-muted">After settlement you take back whatever winners can't claim, plus 80% of fees.</p>
            </dl>

            {eid && (
              <details className="mt-4 border-t border-line pt-3">
                <summary className="cursor-pointer text-[14px] text-muted">Details</summary>
                <dl className="mt-2 grid gap-1 text-[13px] text-muted">
                  <div>
                    Event id <span className="num break-all text-soft">{eid}</span>
                  </div>
                  {marketAddr && (
                    <div>
                      Market address <span className="num break-all text-soft">{marketAddr}</span>
                    </div>
                  )}
                  <div>Two instructions: create_market, then open_market (one transaction if it fits, otherwise two).</div>
                </dl>
              </details>
            )}

            {error && <p className="mt-4 text-[15px]" style={{ color: "var(--no)" }}>{error}</p>}
            {!config.collateralMint && sourceKind !== "mock" && (
              <p className="mt-4 text-[14px] text-muted">This build has no collateral mint set (VITE_COLLATERAL_MINT), so markets cannot be created from it.</p>
            )}
            {created ? (
              <Link to={`/m/${created}`} className="btn btn--primary btn--block mt-5">
                Open your market
              </Link>
            ) : (
              <button type="button" className="btn btn--primary btn--block mt-5" disabled={busy || !!error || !built} onClick={create}>
                {!actor.address ? "Connect wallet to create" : busy ? "Waiting…" : `Create market, deposit ${usd(subsidy + Number(keeperBounty))} USDC`}
              </button>
            )}
            {progress && (
              <div className="mt-4">
                <FinalityTimer progress={progress} />
              </div>
            )}
          </section>
        </aside>
      </div>
    </div>
  );
}
