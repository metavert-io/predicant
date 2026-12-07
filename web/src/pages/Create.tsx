import { ChartLineUp, Globe, Plus } from "@phosphor-icons/react";
import { PublicKey } from "@solana/web3.js";
import { ReactNode, useCallback, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { Hint } from "../components/bits";
import { FinalityTimer, useTx } from "../components/tx";
import { CreateParams, upfrontCost } from "../lib/actions";
import { config } from "../lib/config";
import { MAX_BATCH_SLOTS, MIN_BATCH_SLOTS, MIN_TRADING_SECS, STAKE_CAP_MULTIPLE, tradingEnd as tradingEndOf } from "../lib/constants";
import { useWarningInputs } from "../components/Warnings";
import { useData } from "../lib/data";
import { WebRulePicker, WebPick } from "../components/WebRulePicker";
import { PricePick, PriceRulePicker } from "../components/PriceRulePicker";
import { PriceOpening } from "../components/PriceMarket";
import { TagInput } from "../components/Tags";
import { MAX_TAGS, normalizeTag } from "../lib/tags";
import { priceRuleProblem, priceTestFromSpec, pythRuleView } from "../lib/price";
import { feePerShare } from "../lib/clearing";
import { eventIdHex, EventSpec, hexToBytes } from "../lib/eventspec";
import { duration, parseAmount, pct, slotsToSeconds, usd } from "../lib/format";
import { useTimes, When, ZonedInput } from "../lib/timezone";
import { worstCaseLoss } from "../lib/lmsr";
import { marketPda } from "../lib/pda";
import { fmtDollars, headline, ruleSymbolic, ruleText } from "../lib/render";
import { ContextLine } from "../components/ContextLine";
import type { MarketView, RuleKind, RuleView } from "../lib/types";
import { MAX_FEE_RATE_BPS, MIN_PRICE_CHALLENGE_SLOTS, MIN_WEB_CHALLENGE_SLOTS, webRuleProblem, webRuleView } from "../lib/webproof";
import { CASH } from "../lib/cash";

/** Kinds a new market can have. Token supply markets are retired for now (a bundle can stage the supply around the reading). */
type CreateKind = Extract<RuleKind, "pyth_price" | "web_proof">;

const KINDS: Array<[CreateKind, string, string, ReactNode]> = [
  ["pyth_price", "Price", "SOL or BTC at a set time, from Pyth: above or below a price, within a range, or a move from the price when trading opens.", <ChartLineUp size={22} key="p" />],
  ["web_proof", "Web proof", "A game result, a weather reading or a public figure, read from the web by registered witnesses.", <Globe size={22} key="g" />],
];

/** Defaults (the same as the gateway's /v1/tx/create-market). */
const KEEPER_BOUNTY = 2_000_000n;
const WEB_CHALLENGE_CHOICES = [MIN_WEB_CHALLENGE_SLOTS, 1_500, 3_000, 9_000];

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

/** Three days out at 21:00 UTC, as unix seconds. */
function defaultClose(): number {
  const d = new Date(Date.now() + 3 * 86_400_000);
  d.setUTCHours(21, 0, 0, 0);
  return d.getTime() / 1000;
}

/** A USDC amount typed by the creator, or an error. */
function money(text: string, what: string): { v: bigint; error: string | null } {
  const v = parseAmount(text);
  return v === null ? { v: 0n, error: `${what}: write an amount in ${CASH}, like 0.25.` } : { v, error: null };
}

function CostRow({ k, v, hint, strong }: { k: string; v: bigint | number; hint?: ReactNode; strong?: boolean }) {
  return (
    <div className={`flex justify-between gap-3 ${strong ? "border-t border-line pt-2" : ""}`}>
      <dt className={`flex items-center gap-1 ${strong ? "" : "text-soft"}`}>
        {k}
        {hint && <Hint>{hint}</Hint>}
      </dt>
      <dd className={`num m-0 ${strong ? "text-[18px]" : ""}`} style={strong ? { color: "var(--p-accent)" } : undefined}>
        {usd(v)} {CASH}
      </dd>
    </div>
  );
}

export function CreatePage() {
  const { kind: sourceKind, chain, health } = useData();
  const { run, progress, busy, actor } = useTx();
  const [kind, setKind] = useState<CreateKind>("web_proof");
  const [pricePick, setPricePick] = useState<PricePick | null>(null);
  const onPricePick = useCallback((p: PricePick) => setPricePick(p), []);
  const [web, setWeb] = useState<WebPick | null>(null);
  const times = useTimes();
  // Unix seconds, read and shown in the viewer's time zone (NaN: empty).
  const [close, setClose] = useState(defaultClose);
  // Optional: stop trading before close (empty: trade until close).
  const [tradingEnd, setTradingEnd] = useState(NaN);
  const [openBps, setOpenBps] = useState(5000);
  const [liquidity, setLiquidity] = useState("100");
  const [feeRate, setFeeRate] = useState("0.02");
  const [placementFee, setPlacementFee] = useState("0.01");
  const [witnessFee, setWitnessFee] = useState("0.25");
  const [clearReward, setClearReward] = useState("0.01");
  const [clearReserve, setClearReserve] = useState("1");
  const [batchSlots, setBatchSlots] = useState(10);
  const [webChallenge, setWebChallenge] = useState(MIN_WEB_CHALLENGE_SLOTS);
  const [created, setCreated] = useState<string | null>(null);
  // A price market created but not open yet: its opening steps run next.
  const [opening, setOpening] = useState<string | null>(null);
  const [tags, setTags] = useState<string[]>([]);
  const [tagNote, setTagNote] = useState<string | null>(null);
  const tagsOk = useTagsSupported(sourceKind, chain, health === null ? null : (health.tags_supported ?? undefined));

  const isWeb = kind === "web_proof";
  const typedClose = Math.floor(close);
  // Event templates close trading at the event's scheduled start.
  const closeTs = isWeb && web?.closeTs != null ? web.closeTs : typedClose;
  // Templates already stop trading at the event's start, so they don't take an earlier end.
  const takesTradingEnd = !(isWeb && web?.closeTs != null);
  const tradingEndTs = takesTradingEnd && Number.isFinite(tradingEnd) ? Math.floor(tradingEnd) : undefined;
  const tradingEndError =
    tradingEndTs === undefined
      ? null
      : !Number.isFinite(tradingEndTs)
        ? "Pick a valid time for trading to stop."
        : tradingEndTs < Date.now() / 1000 + 180
          ? "Trading has to run for at least a few minutes: pick a later time for it to stop."
          : tradingEndTs > closeTs
            ? "Trading has to stop at or before the close time."
            : null;
  const b = parseAmount(liquidity) ?? 0n;
  const challengeSlots = isWeb ? webChallenge : MIN_PRICE_CHALLENGE_SLOTS;
  const rate = Number(feeRate);
  const feeBps = Math.round(rate * 10_000);
  const feeError = !/^\s*\d*\.?\d+\s*$/.test(feeRate) || !Number.isFinite(rate) || feeBps < 0 || feeBps > MAX_FEE_RATE_BPS ? "The fee rate is 0 to 0.07." : null;
  const orderFee = money(placementFee, "Placement fee");
  const wFee = money(witnessFee, "Witness fee");
  const cReward = money(clearReward, "Clearing reward");
  const cReserve = money(clearReserve, "Clearing reserve");
  const moneyError =
    orderFee.error ?? (isWeb ? wFee.error : null) ?? cReward.error ?? cReserve.error ?? (cReward.v > cReserve.v
      ? "The clearing reward can't be more than its reserve."
      : cReward.v > orderFee.v
        ? "The clearing reward can't be more than the placement fee (otherwise one tiny order per batch could drain the reserve)."
        : null);

  const built = useMemo((): { spec: EventSpec; rule: RuleView; error: string | null } | null => {
    let error: string | null = null;
    if (!Number.isFinite(closeTs)) return null;
    if (closeTs < Date.now() / 1000 + 120) error = "Pick a close time at least a few minutes from now.";
    if (kind === "pyth_price") {
      if (!pricePick) return null;
      const r = pricePick.rule;
      if (!r || pricePick.error) return { spec: null as never, rule: {}, error: pricePick.error ?? "Fill in the rule." };
      const rule = pythRuleView({
        feed_id: r.feedId,
        expo: r.expo,
        mint: r.mint,
        test: priceTestFromSpec(r.test),
        max_conf_bps: r.maxConfBps,
        max_delay_secs: r.maxDelaySecs,
        witnesses: r.witnesses,
        threshold: r.threshold,
      }) as unknown as RuleView;
      return { spec: { version: 1, closeTs, rule: r }, rule, error: error ?? priceRuleProblem(r) };
    }
    // Web proof: the template (or the advanced editor) plus the chosen witnesses.
    if (!web) return null;
    if (web.error) return { spec: null as never, rule: {}, error: web.error };
    const d = web.draft;
    // A final-result market stops trading at observe_after; without one, at close.
    const observeAfter = d.mode === "final_result" && !d.observeAfter ? closeTs : d.observeAfter;
    const spec: EventSpec = {
      version: 1,
      closeTs,
      rule: {
        kind: "web_proof",
        sources: d.sources,
        sourcesNeeded: d.sourcesNeeded,
        witnesses: web.witnesses,
        threshold: web.threshold,
        maxAgeSecs: d.maxAgeSecs,
        graceSecs: d.graceSecs,
        mode: d.mode,
        observeAfter,
      },
    };
    const problem = spec.rule.kind === "web_proof" ? webRuleProblem(spec.rule, closeTs) : null;
    const rule = webRuleView({
      sources: d.sources,
      sources_needed: d.sourcesNeeded,
      witnesses: web.witnesses,
      threshold: web.threshold,
      max_age_secs: d.maxAgeSecs,
      grace_secs: d.graceSecs,
      mode: d.mode,
      observe_after: observeAfter,
    }) as unknown as RuleView;
    return { spec, rule, error: problem ?? error };
  }, [kind, pricePick, web, closeTs]);

  const p = openBps / 10_000;
  const worst = worstCaseLoss(Number(b), p);
  const subsidy = BigInt(Math.ceil(worst) + 2);
  const maxVault = 0n;
  const nWitnesses = isWeb ? (web?.witnesses.length ?? 0) : 0;
  const params: CreateParams = {
    b,
    initialPriceBps: openBps,
    feeBps,
    batchSlots,
    challengeSlots,
    keeperBounty: KEEPER_BOUNTY,
    maxVault,
    witnessFee: isWeb ? wFee.v : 0n,
    clearReward: cReward.v,
    clearReserve: cReserve.v,
    orderFee: orderFee.v,
  };
  const total = upfrontCost(subsidy, params, nWitnesses);
  // A web market holds at most 20× its cheapest quorum's stake, valued at the
  // SOL price when it opens (program: stake_cap). An estimate at today's price.
  const { solPrice } = useWarningInputs(isWeb);
  const stakeCapUsd = isWeb && web?.quorumStake != null && solPrice != null ? STAKE_CAP_MULTIPLE * (web.quorumStake / 1e9) * solPrice : null;
  const stakeCapError =
    stakeCapUsd != null && stakeCapUsd <= Number(subsidy) / 1e6
      ? `At ${STAKE_CAP_MULTIPLE}× your witnesses' stake this market could hold about ${fmtDollars(Math.round(stakeCapUsd * 100), 2)}, less than its liquidity needs up front: lower the liquidity or pick better-staked witnesses.`
      : null;
  const liquidityError = b < 1_000n ? `Liquidity must be at least 0.001 ${CASH}.` : b > 1_000_000_000_000_000n ? `Liquidity can be at most 1,000,000,000 ${CASH}.` : null;
  // create_market::MIN_TRADING_SECS: trading must still run a minute when the market is
  // created (orders stop a batch and 15 s before its end), with a minute's room for signing.
  const webObserveAfter = built && !built.error && built.spec.rule.kind === "web_proof" && built.spec.rule.mode === "final_result" ? built.spec.rule.observeAfter : undefined;
  const tradingTooShort =
    Number.isFinite(closeTs) && tradingEndOf(closeTs, batchSlots, webObserveAfter, tradingEndTs) < Date.now() / 1000 + MIN_TRADING_SECS + 60
      ? "Trading would be over almost as soon as the market is created: pick a later close (or end of trading), or a shorter batch length."
      : null;
  const error = built?.error ?? tradingEndError ?? tradingTooShort ?? liquidityError ?? stakeCapError ?? feeError ?? moneyError;
  const preview: Pick<MarketView, "rule_kind" | "rule" | "close_ts"> | null = built && !built.error ? { rule_kind: kind, rule: built.rule, close_ts: closeTs } : null;
  const eid = built && !built.error ? eventIdHex(built.spec) : null;
  const marketAddr = eid && actor.address ? marketPda(hexToBytes(eid), new PublicKey(actor.address)).toBase58() : null;

  async function create() {
    if (!built || error) return;
    if (!actor.address) return actor.connect();
    const collateralMint = config.collateralMint ?? "";
    if (!collateralMint && sourceKind !== "mock") {
      return;
    }
    const isPrice = built.spec.rule.kind === "pyth_price";
    const withTags = tagsOk && tags.length ? tags : undefined;
    const r = await run(
      {
        type: "create",
        creator: actor.address,
        spec: built.spec,
        params,
        collateralMint,
        tags: withTags,
        ...(tradingEndTs !== undefined && tradingEndTs < closeTs ? { tradingEndTs } : {}),
      },
      { success: isPrice ? "Market created: now its opening checks" : "Market created and funded" },
    );
    const skipped = r?.extra?.tags_skipped as string | undefined;
    if (r && skipped) setTagNote(`Created without tags: ${skipped}.`);
    const addr = (r?.extra?.market as string | undefined) ?? marketAddr;
    if (r && addr) {
      if (isPrice) setOpening(addr);
      else setCreated(addr);
    }
  }

  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[760px]">
        <h1 className="text-[40px] leading-[1.05] sm:text-[56px]">Create a prediction market</h1>
        <p className="mt-4 text-[18px] text-soft">
          Pick the reading it settles on, fund the market maker, sign twice. The title and the rule are written from your choices, so the market can only ever mean what its code
          checks.
        </p>
      </header>

      <div className="mt-10 grid items-start gap-6 lg:grid-cols-12">
        <div className="grid min-w-0 grid-cols-1 gap-6 lg:col-span-7">
          <Step n={1} title="What it settles on">
            <div className="grid gap-3 sm:grid-cols-2">
              {KINDS.map(([k, title, hint, icon]) => (
                <button
                  key={k}
                  type="button"
                  aria-pressed={kind === k}
                  onClick={() => setKind(k)}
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
            <p className="text-[13px] text-muted">
              Token supply markets are retired for now: a single transaction bundle could mint, read and burn around the reading. Existing ones still trade and settle.
            </p>
          </Step>

          <Step n={2} title="The rule">
            {kind === "pyth_price" && <PriceRulePicker onChange={onPricePick} />}
            {isWeb && <WebRulePicker onChange={setWeb} closeTs={Number.isFinite(closeTs) ? closeTs : 0} challengeSlots={challengeSlots} />}
            {isWeb && web?.closeTs != null ? (
              <p className="text-[14px] text-soft">
                Trading closes <span className="num text-ink"><When ts={web.closeTs} /></span>, when the event starts, so nobody trades on a result already known. Orders stop 15
                seconds before that.
              </p>
            ) : (
              <div className="field">
                <label htmlFor="close">Close time ({times.label})</label>
                <ZonedInput id="close" ts={close} onChange={setClose} />
                <span className="field__hint">
                  {isWeb && web
                    ? web.draft.mode === "final_result"
                      ? "Trading stops here at the latest: set it before the result can be known. Evidence can still arrive during the grace period after close."
                      : "The deadline: YES needs a reading fetched before it."
                    : "Orders stop 15 seconds before close."}
                </span>
              </div>
            )}
            {takesTradingEnd && (
              <div className="field">
                <label htmlFor="trading-end">Stop trading early ({times.label}, optional)</label>
                <ZonedInput id="trading-end" ts={tradingEnd} onChange={setTradingEnd} />
                <span className="field__hint">
                  Leave empty to trade until close. For a game, its start time; for a price, some time before the reading. People who learn the answer late trade against your
                  liquidity, so stopping early protects it. The result is still read at close.
                </span>
              </div>
            )}
          </Step>

          <Step n={3} title="Opening price and liquidity">
            <div className="field">
              <label htmlFor="open" className="flex items-center justify-between">
                <span>Opening YES price</span>
                <span className="num text-ink">{(p * 100).toFixed(0)}¢</span>
              </label>
              <input id="open" type="range" min={100} max={9900} step={100} value={openBps} onChange={(e) => setOpenBps(Number(e.target.value))} />
              <span className="field__hint">Where trading starts ({pct(p)}). The further from 50¢, the less you can lose if the crowd moves it back.</span>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <div className="field">
                <label htmlFor="b" className="flex items-center gap-1">
                  Liquidity ({CASH})
                  <Hint>The market maker's depth, b. With b = 100, buying about 10 {CASH} of YES at 50¢ moves the price about 5¢.</Hint>
                </label>
                <input id="b" className="input input--num" inputMode="decimal" value={liquidity} onChange={(e) => setLiquidity(e.target.value)} />
                {isWeb && (
                  <span className="field__hint">
                    A web market holds at most {STAKE_CAP_MULTIPLE}× the stake of the {web?.threshold ?? "k"} least-staked witnesses you list, valued at the SOL price when it
                    opens
                    {stakeCapUsd != null ? `: about ${fmtDollars(Math.round(stakeCapUsd * 100), 2)} at today's price` : ""}. The stake makes a false result costly for them; it isn't insurance.
                  </span>
                )}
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
            <div className="grid gap-4 sm:grid-cols-2">
              <div className="field">
                <label htmlFor="ofee" className="flex items-center gap-1">
                  Placement fee ({CASH})
                  <Hint>Every order pays this when placed, filled or not, and it is burned when its batch clears: nobody gets it, you included. It makes filling a batch with orders that can't fill cost something.</Hint>
                </label>
                <input id="ofee" className="input input--num" inputMode="decimal" value={placementFee} onChange={(e) => setPlacementFee(e.target.value)} aria-invalid={!!orderFee.error} />
              </div>
              <div className="field">
                <label htmlFor="batch">Batch length</label>
                <select id="batch" className="input" value={batchSlots} onChange={(e) => setBatchSlots(Number(e.target.value))}>
                  {[MIN_BATCH_SLOTS, 10, 25, 50, MAX_BATCH_SLOTS].map((s) => (
                    <option key={s} value={s}>
                      {s} slots, about {duration(slotsToSeconds(s))}
                    </option>
                  ))}
                </select>
                <span className="field__hint">How long each batch collects orders before they all fill at one price. At least {MIN_BATCH_SLOTS} slots.</span>
              </div>
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <div className="field">
                <label htmlFor="creward" className="flex items-center gap-1">
                  Clearing reward ({CASH})
                  <Hint>Paid to whoever clears a batch with at least one fill, from the reserve, so keepers clear promptly. At most the placement fee. What's left of the reserve comes back after settlement.</Hint>
                </label>
                <input id="creward" className="input input--num" inputMode="decimal" value={clearReward} onChange={(e) => setClearReward(e.target.value)} />
              </div>
              <div className="field">
                <label htmlFor="creserve">Clearing reserve ({CASH})</label>
                <input id="creserve" className="input input--num" inputMode="decimal" value={clearReserve} onChange={(e) => setClearReserve(e.target.value)} />
                <span className="field__hint">
                  {cReward.v > 0n && cReserve.v >= cReward.v ? `Pays about ${(cReserve.v / cReward.v).toString()} clearings.` : "Funded at opening."}
                </span>
              </div>
            </div>
            {isWeb && (
              <div className="grid gap-4 sm:grid-cols-2">
                <div className="field">
                  <label htmlFor="wfee" className="flex items-center gap-1">
                    Witness fee ({CASH} each)
                    <Hint>Paid once to each listed witness's operator for one timely signed reading of any result, a failed fetch included. It pays for the service and doesn't depend on the outcome.</Hint>
                  </label>
                  <input id="wfee" className="input input--num" inputMode="decimal" value={witnessFee} onChange={(e) => setWitnessFee(e.target.value)} aria-invalid={!!wFee.error} />
                  <span className="field__hint">
                    {nWitnesses} witness{nWitnesses === 1 ? "" : "es"} × {usd(wFee.v)} = {usd(wFee.v * BigInt(nWitnesses))} {CASH}, funded at opening.
                  </span>
                </div>
                <div className="field">
                  <label htmlFor="cwin">Challenge window</label>
                  <select id="cwin" className="input" value={webChallenge} onChange={(e) => setWebChallenge(Number(e.target.value))}>
                    {WEB_CHALLENGE_CHOICES.map((s) => (
                      <option key={s} value={s}>
                        {s} slots, about {duration(slotsToSeconds(s))}
                      </option>
                    ))}
                  </select>
                  <span className="field__hint">After a claim, how long f + 1 witnesses who saw the opposite can challenge it. At least {MIN_WEB_CHALLENGE_SLOTS} slots.</span>
                </div>
              </div>
            )}
          </Step>

          {tagsOk && (
            <Step n={4} title="Tags">
              <TagInput value={tags} onChange={setTags} disabled={busy || !!created || !!opening} />
              {isWeb && web && <SuggestedTags suggestions={web.tags} value={tags} onChange={setTags} disabled={busy || !!created || !!opening} />}
            </Step>
          )}
        </div>

        <aside className="min-w-0 lg:col-span-5">
          <section className="card p-5 sm:p-6" aria-labelledby="preview">
            <h2 id="preview" className="text-[22px]">
              Your market
            </h2>
            <p className="mt-4 text-[22px] leading-snug">{preview ? headline(preview, { timeZone: times.zone }) : <span className="text-muted">Fill in the rule to see it.</span>}</p>
            {preview && <ContextLine m={preview} className="mt-2 text-[15px] leading-relaxed text-soft" />}
            {tagsOk && tags.length > 0 && (
              <ul className="mt-3 flex flex-wrap gap-1.5" aria-label="Tags">
                {tags.map((t) => (
                  <li key={t} className="tag">
                    {t}
                  </li>
                ))}
              </ul>
            )}
            {preview && <p className="mt-3 text-[14px] leading-relaxed text-soft [overflow-wrap:anywhere]">{ruleText(kind, preview.rule, closeTs)}</p>}
            {preview && (
              <details className="mt-3">
                <summary className="cursor-pointer text-[14px] text-muted">Rules as code</summary>
                <pre className="code mt-2 text-[12px]">{ruleSymbolic(kind, preview.rule, closeTs, Math.floor(Date.now() / 1000))}</pre>
              </details>
            )}

            <dl className="mt-6 grid gap-2 border-t border-line pt-4 text-[15px]">
              <p className="label">Up-front cost</p>
              <CostRow k="Most you can lose (subsidy)" v={subsidy} hint="b · ln(1 / min(p, 1 − p)): the market maker's worst case, deposited up front. Whatever traders do, you never owe more." />
              <CostRow k="Keeper bounty" v={KEEPER_BOUNTY} hint="Paid at settlement to whoever posted the deciding reading or claim (or the challenger, if a challenge made it INVALID)." />
              {isWeb && <CostRow k={`Witness pay (${nWitnesses} × ${usd(wFee.v)})`} v={wFee.v * BigInt(nWitnesses)} hint="Whatever isn't paid out comes back a day after the grace period ends." />}
              <CostRow k="Clearing reserve" v={cReserve.v} hint="Whatever isn't paid out comes back after settlement." />
              <CostRow k="You deposit" v={total} strong />
              <p className="text-[13px] text-muted">
                After settlement you take back whatever winners can't claim, the unspent reserve and witness pay, and 80% of trading fees. Placement fees are burned.
              </p>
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
                  <div>
                    {kind === "pyth_price"
                      ? "Four transactions: create_market; check_volume and record_open_price (witness readings and a fresh Pyth price); then open_market, which takes your deposit. The last three within 10 minutes."
                      : "Two instructions: create_market, then open_market (one transaction if it fits, otherwise two)."}
                    {tagsOk && tags.length > 0 && " Tags go in with create_market as a tag_market instruction."}
                  </div>
                </dl>
              </details>
            )}

            {error && <p className="mt-4 text-[15px]" style={{ color: "var(--no)" }}>{error}</p>}
            {tagNote && <p className="mt-4 text-[14px] text-muted">{tagNote}</p>}
            {!config.collateralMint && sourceKind !== "mock" && (
              <p className="mt-4 text-[14px] text-muted">This build has no collateral mint set (VITE_COLLATERAL_MINT), so markets cannot be created from it.</p>
            )}
            {opening && !created ? (
              <div className="mt-5 border-t border-line pt-4">
                <p className="label">Opening your market</p>
                <p className="mt-1 text-[14px] text-muted">Three more signatures. The witnesses are asked as each step runs; this can take up to a minute.</p>
                <div className="mt-4">
                  <PriceOpening address={opening} autoStart onOpened={() => setCreated(opening)} />
                </div>
              </div>
            ) : created ? (
              <Link to={`/m/${created}`} className="btn btn--primary btn--block mt-5">
                Open your market
              </Link>
            ) : (
              <button type="button" className="btn btn--primary btn--block mt-5" disabled={busy || !!error || !built} onClick={create}>
                {!actor.address
                  ? "Connect wallet to create"
                  : busy
                    ? "Waiting…"
                    : kind === "pyth_price"
                      ? `Create market (4 signatures), deposit ${usd(total)} ${CASH}`
                      : `Create market, deposit ${usd(total)} ${CASH}`}
              </button>
            )}
            {progress && !opening && (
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

/**
 * Whether the deployed program takes tags, so the form offers them only then:
 * the gateway's answer when it has one, else the program's own code (read
 * once). Demo data always takes them.
 */
function useTagsSupported(kind: string, chain: { tagsSupported(): Promise<boolean> }, fromGateway: boolean | null | undefined): boolean {
  const [ok, setOk] = useState(kind === "mock");
  useEffect(() => {
    if (kind === "mock") return setOk(true);
    if (kind === "gateway" && typeof fromGateway === "boolean") return setOk(fromGateway);
    // The gateway's health hasn't arrived yet: wait for it rather than read the chain.
    if (kind === "gateway" && fromGateway === null) return;
    let live = true;
    chain.tagsSupported().then((v) => live && setOk(v));
    return () => {
      live = false;
    };
  }, [kind, chain, fromGateway]);
  return ok;
}

/** Tags suggested from what the rule picker picked: one click adds each, while there's room. */
function SuggestedTags({ suggestions, value, onChange, disabled }: { suggestions: string[]; value: string[]; onChange: (t: string[]) => void; disabled?: boolean }) {
  const open = suggestions.filter((t) => !value.includes(t) && !("error" in normalizeTag(t)));
  if (!open.length || value.length >= MAX_TAGS) return null;
  return (
    <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Suggested tags">
      <span className="text-[13px] text-muted">Suggested:</span>
      {open.map((t) => (
        <button key={t} type="button" className="tag" disabled={disabled} onClick={() => onChange([...value, t].slice(0, MAX_TAGS))} aria-label={`Add tag ${t}`}>
          <Plus size={11} aria-hidden /> {t}
        </button>
      ))}
    </div>
  );
}
