import { CheckCircle, CircleNotch, Coins } from "@phosphor-icons/react";
import { ReactNode, useCallback, useEffect, useRef, useState } from "react";
import type { Action } from "../lib/actions";
import { useData } from "../lib/data";
import { relative, shortAddr } from "../lib/format";
import { When } from "../lib/timezone";
import { marketDataUrl, MAX_PRICE_GAP_BPS, MIN_DAILY_VOLUME_USD, PRICE_SOURCES, pythRule, usdWhole, VOLUME_MAX_AGE_SECS } from "../lib/price";
import { feedPrice } from "../lib/render";
import type { MarketView } from "../lib/types";
import { ExplorerLink } from "./bits";
import { FinalityTimer, useTx } from "./tx";

/** The opening price for people; the exact recorded value on hover. */
function OpenPrice({ m }: { m: MarketView }) {
  const exact = m.open_price_display;
  return exact ? <span className="num" title={exact}>{feedPrice(m.rule, exact)}</span> : <span className="num">${m.open_price}</span>;
}

function Fact({ k, children }: { k: string; children: ReactNode }) {
  return (
    <div className="grid gap-1 border-t border-line py-3 sm:grid-cols-[180px_1fr] sm:gap-6">
      <dt className="text-[14px] text-muted">{k}</dt>
      <dd className="m-0 min-w-0 text-[16px] leading-relaxed [overflow-wrap:anywhere]">{children}</dd>
    </div>
  );
}

/** A price market's token, its volume check and its opening price. */
export function PriceFacts({ m }: { m: MarketView }) {
  const r = pythRule(m.rule);
  const n = (r.witnesses ?? []).length;
  const checked = m.volume_checked_ts ?? 0;
  const opened = m.open_publish_time ?? 0;
  const sources = r.volume_sources?.length ? r.volume_sources : Array.from({ length: PRICE_SOURCES }, (_, i) => marketDataUrl(r.mint, i));
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="token">
      <div className="flex items-center gap-2">
        <Coins size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
        <h2 id="token" className="text-[24px]">
          The token and its opening
        </h2>
      </div>
      <dl className="mt-4">
        <Fact k="Token">
          <ExplorerLink id={r.mint}>{shortAddr(r.mint)}</ExplorerLink>
          <span className="num mt-1 block break-all text-[13px] text-muted">{r.mint}</span>
        </Fact>
        <Fact k="Volume check">
          {checked > 0 ? (
            <>
              Passed <When ts={checked} /> ({relative(checked)}): {r.threshold} of {n} witnesses read at least {usdWhole(MIN_DAILY_VOLUME_USD)} of trading in the previous day.
            </>
          ) : (
            <>Not done yet. {r.threshold} of {n} witnesses must read at least {usdWhole(MIN_DAILY_VOLUME_USD)} of trading in the previous day before the market opens.</>
          )}
          <span className="mt-1 block text-[13px] text-muted">
            Either fixed source is enough:{" "}
            {sources.map((url, i) => (
              <span key={url}>
                {i > 0 && " or "}
                <a className="link break-all" href={url} target="_blank" rel="noreferrer">
                  {i === 0 ? "CoinGecko's token price and 24-hour volume (every venue)" : "GeckoTerminal's token page (Solana's on-chain pools)"}
                </a>
              </span>
            ))}
            .
          </span>
        </Fact>
        <Fact k="Opening price">
          {opened > 0 ? (
            <>
              <OpenPrice m={m} />, Pyth's verified price published <When ts={opened} />. Witnesses' prices agreed with it to within{" "}
              {MAX_PRICE_GAP_BPS / 100}%.
            </>
          ) : (
            <>Not recorded yet. It is a fresh Pyth price taken just before trading starts; witnesses' prices must agree with it to within {MAX_PRICE_GAP_BPS / 100}%.</>
          )}
        </Fact>
      </dl>
    </section>
  );
}

type StepId = "check_volume" | "open_price" | "open";
const STEPS: Array<[StepId, string, string]> = [
  ["check_volume", "Volume check", `Witnesses read the token's 24-hour volume (at least ${usdWhole(MIN_DAILY_VOLUME_USD)}).`],
  ["open_price", "Opening price", `A fresh Pyth price, with witnesses' prices within ${MAX_PRICE_GAP_BPS / 100}% of it.`],
  ["open", "Open", "The creator funds the market maker and trading starts."],
];

/** Which opening steps are done and still fresh enough to open on. */
function doneSteps(m: MarketView, now: number): Record<StepId, boolean> {
  const volume = (m.volume_checked_ts ?? 0) > 0 && now - (m.volume_checked_ts ?? 0) <= VOLUME_MAX_AGE_SECS - 120;
  const price = (m.open_publish_time ?? 0) > 0 && now - (m.open_publish_time ?? 0) <= VOLUME_MAX_AGE_SECS - 30;
  return { check_volume: volume || !!m.opened, open_price: price || !!m.opened, open: !!m.opened };
}

/**
 * The three steps after creating a price market, each a signed transaction:
 * the volume check and opening price (anyone may send them; the witnesses are
 * asked through their registered endpoints, or by the gateway), then open
 * (the creator). The market must open within 10 minutes of both checks.
 */
export function PriceOpening({ address, autoStart = false, onOpened }: { address: string; autoStart?: boolean; onOpened?: () => void }) {
  const { chain } = useData();
  const { run, progress, busy, actor } = useTx();
  const [m, setM] = useState<MarketView | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [active, setActive] = useState<StepId | null>(null);
  const [failed, setFailed] = useState<StepId | null>(null);
  const started = useRef(false);

  // Read from chain: it is fresh the moment a transaction confirms (an indexer may lag).
  const load = useCallback(async () => {
    try {
      const d = await chain.getMarket(address);
      setM(d.market);
      setLoadError(null);
      return d.market;
    } catch (e) {
      setLoadError(e instanceof Error ? e.message : String(e));
      return null;
    }
  }, [chain, address]);

  useEffect(() => {
    void load();
  }, [load]);

  const go = useCallback(async () => {
    if (!actor.address) return actor.connect();
    setFailed(null);
    let cur = (await load()) ?? m;
    for (const [id] of STEPS) {
      if (!cur) return;
      if (doneSteps(cur, Math.floor(Date.now() / 1000))[id]) continue;
      if (id === "open" && cur.creator !== actor.address) {
        setActive(null);
        return;
      }
      setActive(id);
      const action: Action = id === "open" ? { type: "open", creator: actor.address, market: cur } : { type: id, submitter: actor.address, market: cur };
      const r = await run(action, { success: id === "open" ? "Market open: trading has started" : undefined });
      if (!r) {
        setFailed(id);
        setActive(null);
        return;
      }
      cur = (await load()) ?? cur;
    }
    setActive(null);
    if (cur?.opened) onOpened?.();
  }, [actor, load, m, run, onOpened]);

  useEffect(() => {
    if (autoStart && m && !m.opened && !started.current && actor.address) {
      started.current = true;
      void go();
    }
  }, [autoStart, m, go, actor.address]);

  if (loadError && !m) return <p className="text-[14px]" style={{ color: "var(--no)" }}>{loadError}</p>;
  if (!m) return <p className="text-[14px] text-muted">Reading the market…</p>;
  const now = Math.floor(Date.now() / 1000);
  const done = doneSteps(m, now);
  const isCreator = actor.address === m.creator;
  const deadline = Math.min(...[m.volume_checked_ts ?? 0, m.open_publish_time ?? 0].filter((x) => x > 0)) + VOLUME_MAX_AGE_SECS;

  return (
    <div className="grid gap-4">
      <ol className="grid gap-3" aria-label="Opening steps">
        <li className="grid grid-cols-[22px_1fr] items-start gap-3">
          <CheckCircle size={20} weight="fill" style={{ color: "var(--yes)" }} aria-hidden />
          <span>
            <span className="block text-[15px]">Created</span>
            <span className="block text-[13px] text-muted">The rule is fixed and hashed into the market's address.</span>
          </span>
        </li>
        {STEPS.map(([id, title, hint]) => (
          <li key={id} className="grid grid-cols-[22px_1fr] items-start gap-3">
            {done[id] ? (
              <CheckCircle size={20} weight="fill" style={{ color: "var(--yes)" }} aria-hidden />
            ) : active === id ? (
              <CircleNotch size={20} className="animate-spin text-muted" aria-hidden />
            ) : (
              <span className="mx-auto mt-1.5 h-2.5 w-2.5 rounded-full" style={{ background: failed === id ? "var(--no)" : "rgb(255 255 255 / .2)" }} aria-hidden />
            )}
            <span>
              <span className="block text-[15px]">{title}</span>
              <span className="block text-[13px] text-muted">
                {id === "check_volume" && done[id] && m.volume_checked_ts ? <>Passed <When ts={m.volume_checked_ts} />.</> : id === "open_price" && done[id] && m.open_publish_time ? <><OpenPrice m={m} />, published <When ts={m.open_publish_time} />.</> : hint}
                {failed === id && " Didn't go through; you can try again."}
              </span>
            </span>
          </li>
        ))}
      </ol>
      {!m.opened && Number.isFinite(deadline) && deadline > now && (
        <p className="text-[13px] text-muted">The checks stay valid until <When ts={deadline} />: open it before then, or run them again.</p>
      )}
      {!m.opened && !isCreator && done.check_volume && done.open_price && (
        <p className="text-[14px] text-soft">The checks are in. The market's creator ({shortAddr(m.creator)}) opens it.</p>
      )}
      {!m.opened && (
        <button type="button" className="btn btn--primary btn--block" disabled={busy || active !== null} onClick={() => void go()}>
          {!actor.address ? "Connect wallet" : active ? "Working…" : failed ? "Try again" : isCreator ? "Run the checks and open" : "Run the checks"}
        </button>
      )}
      {progress && <FinalityTimer progress={progress} />}
    </div>
  );
}
