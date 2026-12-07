import { PriceFacts, PriceOpening } from "../components/PriceMarket";
import { ArrowLeft, Timer, UsersThree } from "@phosphor-icons/react";
import { Dispatch, SetStateAction, useEffect, useRef, useState } from "react";
import { Link, useParams } from "react-router";
import { ClosesLine, ErrorNote, Hint, PriceChart, Skeleton, Stat, StatusBadge, YesNoBar } from "../components/bits";
import { PanelBoundary } from "../components/Boundary";
import { JustPlaced, OrderTicket } from "../components/OrderTicket";
import { PendingList } from "../components/PendingOrders";
import { RecentTrades } from "../components/Trades";
import { ClaimList, CompleteSets, HowItSettles, SettlePanel } from "../components/Resolution";
import { WarningsPanel } from "../components/Warnings";
import { EvidencePanel, RulesAsCode, SettleExamples, SourcesPanel, TrustPanel } from "../components/WebProof";
import { marketTradingEnd } from "../lib/constants";
import { neverOpened } from "../lib/marketlist";
import { useData, useLoad, useSlot } from "../lib/data";
import { cents, duration, slotsToSeconds, usd, usdCompact } from "../lib/format";
import { UTC } from "../lib/time";
import { useTimes, When } from "../lib/timezone";
import { worstCaseLoss } from "../lib/lmsr";
import { headline, KIND_LABEL } from "../lib/render";
import { ContextLine } from "../components/ContextLine";
import { TagChips } from "../components/Tags";
import { myOrders } from "../lib/portfolio";
import { DONE_MS, EVIDENCE_WAIT_SECS, onTheWay, progressOf, waitsForEvidence, withReported, type Progress, type Seen, type TrackedOrder } from "../lib/tradeprogress";
import { TradeProgressList } from "../components/TradeProgress";
import { useBalances } from "../lib/balances";
import type { BatchView, MarketView, PendingOrderEntry, PortfolioView, TradeView } from "../lib/types";
import { useActor } from "../lib/wallet";
import { PositionBanner, useMyPositions, usePortfolioUpdates } from "../components/MyPosition";
import { CASH } from "../lib/cash";

function OpenBatch({ m, batches }: { m: MarketView; batches: BatchView[] }) {
  const slot = useSlot(200);
  const open = m.open_batch;
  const closed = marketTradingEnd(m) <= Date.now() / 1000 || m.status !== "trading";
  if (closed) return null;
  const left = open ? open.close_slot - slot : 0;
  const live = open && left > 0;
  const total = m.batch_slots;
  const frac = live ? Math.max(0, Math.min(1, left / Math.max(total, left))) : 0;
  const batch = open ? batches.find((b) => b.id === open.id) : undefined;
  const yes = batch?.orders.filter((o) => o.side === "yes").length ?? 0;
  const no = batch?.orders.filter((o) => o.side === "no").length ?? 0;
  return (
    <div className="card p-5">
      <div className="flex items-center justify-between gap-3">
        <p className="flex items-center gap-2 text-[18px]">
          <Timer size={20} aria-hidden /> {live ? `Batch #${open!.id} is collecting orders` : open ? `Batch #${open.id} is clearing` : "No batch open"}
        </p>
        {live && (
          <span className="num shrink-0 whitespace-nowrap text-[20px]" title={`${left} slots`}>
            {duration(slotsToSeconds(left))}
          </span>
        )}
      </div>
      {live ? (
        <>
          <div className="mt-3 h-1.5 overflow-hidden rounded-full bg-white/10" aria-hidden>
            <div className="h-full rounded-full transition-[width] duration-200 ease-linear" style={{ width: `${frac * 100}%`, background: "var(--p-accent)" }} />
          </div>
          <p className="mt-3 text-[15px] text-soft">
            <span className="num text-ink">{open!.orders}</span> order{open!.orders === 1 ? "" : "s"} so far ({yes} YES, {no} NO) · closes at slot{" "}
            <span className="num">{open!.close_slot.toLocaleString("en-US")}</span>, about <span className="num">{left}</span> slots from now. Then anyone can clear it and every
            YES order fills at one price and every NO order at one minus it.
            {waitsForEvidence(m) && ` In this market it fills about ${EVIDENCE_WAIT_SECS} seconds after its last order, so nobody can trade on a result someone has already seen.`}
          </p>
        </>
      ) : open ? (
        <p className="mt-2 text-[15px] text-soft">
          It closed for new orders.{" "}
          {waitsForEvidence(m)
            ? `It fills about ${EVIDENCE_WAIT_SECS} seconds after its last order, then a keeper clears it; a new order opens the next batch.`
            : "A keeper clears it in the next few slots; a new order opens the next batch."}
        </p>
      ) : (
        <p className="mt-2 text-[15px] text-soft">
          The next order opens batch #{m.next_batch_id}, which collects orders for {duration(slotsToSeconds(m.batch_slots))} ({m.batch_slots} slots).
        </p>
      )}
    </div>
  );
}

function RecentBatches({ batches }: { batches: BatchView[] }) {
  const cleared = batches.filter((b) => b.status === "cleared").slice(0, 6);
  if (!cleared.length) return null;
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="batches">
      <h2 id="batches" className="flex items-center gap-2 text-[24px]">
        <UsersThree size={22} aria-hidden /> Recent batches
        <Hint>Each row is one batch. Every YES order in it filled at the YES price shown and every NO order at the NO price (one minus it, rounded in the market's favour).</Hint>
      </h2>
      <div className="mt-4 overflow-x-auto">
        <table className="w-full min-w-[420px] text-left text-[15px]">
          <thead>
            <tr className="text-[13px] text-muted">
              <th className="pb-2 font-medium">Batch</th>
              <th className="pb-2 font-medium">Orders</th>
              <th className="pb-2 font-medium">YES price</th>
              <th className="pb-2 font-medium">NO price</th>
              <th className="pb-2 text-right font-medium">Moved</th>
            </tr>
          </thead>
          <tbody>
            {cleared.map((b) => {
              const filled = b.orders.filter((o) => o.state !== "excluded").length;
              const vol = b.orders.reduce((a, o) => a + o.amount, 0);
              return (
                <tr key={b.id} className="border-t border-line">
                  <td className="num py-2.5">#{b.id}</td>
                  <td className="py-2.5">
                    {filled}
                    {filled !== b.orders.length && <span className="text-muted"> ({b.orders.length - filled} left out)</span>}
                  </td>
                  <td className="num py-2.5" style={{ color: b.price_yes !== null ? "var(--yes)" : "var(--p-muted)" }}>
                    {b.price_yes !== null ? cents(b.price_yes) : "–"}
                  </td>
                  <td className="num py-2.5" style={{ color: b.price_no !== null ? "var(--no)" : "var(--p-muted)" }}>
                    {b.price_no !== null ? cents(b.price_no) : "–"}
                  </td>
                  <td className="num py-2.5 text-right">{usd(vol)}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </section>
  );
}

/**
 * For a market whose trading stopped before the result is read, once it has:
 * when it stopped, in the viewer's zone. (Until then the line above counts down
 * to it, and the question says when the result is read.)
 */
function EarlyStopLine({ m }: { m: Pick<MarketView, "trading_end_ts" | "close_ts"> }) {
  const end = m.trading_end_ts;
  if (!end || end <= 0 || end >= m.close_ts || end > Date.now() / 1000) return null;
  return (
    <p className="mt-2 max-w-[70ch] text-[13px] text-muted" data-testid="early-stop">
      Trading stopped at <When ts={end} />, before the result is read.
    </p>
  );
}

export function MarketPage() {
  const { address = "" } = useParams();
  const times = useTimes();
  const slot = useSlot(1000);
  const actor = useActor();
  const detail = useLoad((s) => s.getMarket(address), [address], { market: address });
  const history = useLoad((s) => s.history(address), [address], { market: address });
  const portfolio = useLoad(actor.address ? (s) => s.portfolio(actor.address!) : null, [actor.address], { market: address });
  const wide = useWide();
  const priceRef = useRef<HTMLSpanElement>(null);
  const [lastPrice, setLastPrice] = useState<number | null>(null);
  // Orders this page placed, followed step by step until they're in the wallet.
  const [tracked, setTracked] = useState<TrackedOrder[]>([]);
  const seen = useRef<Record<string, Seen>>({});
  // How an order ended when its batch was closed before this page saw it clear:
  // the gateway's trade records, read at most every few seconds while needed.
  const { trades: loadTrades } = useData();
  const [closedTrades, setClosedTrades] = useState<TradeView[] | null>(null);
  const tradesWanted = useRef(false);
  const tradesAt = useRef(0);
  useEffect(() => {
    if (!tradesWanted.current || !loadTrades || Date.now() - tradesAt.current < 3_000) return;
    tradesAt.current = Date.now();
    loadTrades({ market: address, limit: 50 })
      .then((page) => setClosedTrades(page.trades))
      .catch(() => {});
  });
  const balances = useBalances();
  // Cost and average price come from the gateway's records (no RPC); read again after each delivery.
  const myPositions = useMyPositions();
  const { refresh: refreshMine } = usePortfolioUpdates();

  const m = detail.data?.market;
  useEffect(() => {
    if (!m) return;
    if (lastPrice !== null && Math.abs(lastPrice - m.price_yes) > 1e-9 && priceRef.current) {
      priceRef.current.classList.remove("flash");
      void priceRef.current.offsetWidth;
      priceRef.current.classList.add("flash");
    }
    setLastPrice(m.price_yes);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [m?.price_yes]);

  if (detail.error && !m) {
    return (
      <div className="wrap py-16">
        <ErrorNote error={detail.error} onRetry={detail.reload} />
      </div>
    );
  }
  if (!m) {
    return (
      <div className="wrap grid gap-6 py-12 lg:grid-cols-12">
        <Skeleton className="h-[420px] lg:col-span-8" />
        <Skeleton className="h-[420px] lg:col-span-4" />
      </div>
    );
  }

  const reload = () => {
    detail.reload();
    portfolio.reload();
    history.reload();
    refreshMine();
  };
  const onPlaced = (o: JustPlaced) => {
    const at = Date.now();
    setTracked((list) => [
      ...list,
      { id: `${at}-${o.batchId}-${list.length}`, market: m.address, owner: o.owner, batchId: o.batchId, side: o.side, action: o.action, shares: o.shares, limit: o.limit, placedAt: at, baseline: holdings },
    ]);
    // A buy's money (or a sell's shares) leaves the wallet now.
    balances.reload();
    reload();
  };
  const batches = detail.data!.batches;
  const pos = portfolio.data?.positions.find((p) => p.market === m.address) ?? null;
  const holdings = pos ? { yes: pos.yes, no: pos.no } : actor.address && portfolio.data ? { yes: 0, no: 0 } : null;
  const first = history.data?.[0]?.price_yes ?? m.initial_price_bps / 10_000;
  const change = m.price_yes - first;
  const settled = m.status === "settled";
  const progress = progressOf({
    tracked: tracked.filter((t) => t.market === m.address && t.owner === actor.address),
    batches: withReported(m.address, batches, portfolio.data),
    holdings, slot, now: Date.now(), seen: seen.current, trades: closedTrades,
    clearWaitMs: waitsForEvidence(m) ? EVIDENCE_WAIT_SECS * 1_000 : 0 });
  tradesWanted.current = progress.some((p) => p.batch === null && seen.current[p.t.id]?.last !== undefined);
  // Pending and undelivered orders from every view the page has, less the ones followed step by step above them.
  const followed = new Set(progress.filter((p) => p.order).map((p) => `${p.t.batchId}:${p.order!.index}`));
  const mine = actor.address
    ? myOrders({ owner: actor.address, market: m.address, title: headline(m, { timeZone: times.zone }), batches, portfolio: portfolio.data, placed: [], now: Date.now() })
    : null;
  const pendingOthers = (mine?.pending ?? []).filter((p) => !followed.has(`${p.batch_id}:${p.order.index}`));
  const unclaimedOthers = mine ? mine.unclaimed.filter((u) => !followed.has(`${u.batch_id}:${u.order?.index ?? u.index}`)) : null;
  const trade = (
    <PanelBoundary resetKey={detail.data} label="The trade panel">
      <TradeColumn
        m={m}
        batches={batches}
        pos={pos}
        holdings={holdings}
        usdc={portfolio.data?.usdc ?? null}
        unclaimed={unclaimedOthers}
        pending={pendingOthers}
        reload={reload}
        onPlaced={onPlaced}
        progress={progress}
        setTracked={setTracked}
        seen={seen.current}
      />
    </PanelBoundary>
  );

  return (
    <div className="wrap pb-8 pt-8">
      <Link to="/" className="link inline-flex items-center gap-1.5 text-[14px]">
        <ArrowLeft size={14} aria-hidden /> All markets
      </Link>

      <header className="enter mt-5 max-w-[980px]">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
          <span className="label">{KIND_LABEL[m.rule_kind]} market</span>
          <StatusBadge m={m} />
          <span className="text-[13px] text-muted">
            <ClosesLine m={m} /> · <When ts={m.trading_end_ts && m.trading_end_ts < m.close_ts && m.trading_end_ts > Date.now() / 1000 ? m.trading_end_ts : m.close_ts} />
          </span>
        </div>
        <EarlyStopLine m={m} />
        <h1 className="mt-3 text-[30px] leading-[1.12] sm:text-[44px]" title={times.zone === UTC ? undefined : headline(m)}>
          {headline(m, { timeZone: times.zone })}
        </h1>
        {m.test && (
          <p className="mt-2 text-[14px] text-muted" data-testid="test-market-note">
            Test market: made by the site's own automated checks, and left out of market lists.
          </p>
        )}
        <ContextLine m={m} className="mt-3 max-w-[64ch] text-[17px] leading-relaxed text-soft sm:text-[19px]" />
        <TagChips tags={m.tags} className="mt-4" />
      </header>

      <PositionBanner m={m} held={holdings} hist={myPositions?.get(m.address)} coming={comingWords(onTheWay(progress))} pendingOrders={pendingOthers.length} />

      <div className="mt-8 grid items-start gap-6 lg:grid-cols-12">
        <div className="grid min-w-0 grid-cols-1 gap-6 lg:col-span-8">
          <section className="card min-w-0 p-5 sm:p-6" aria-label="Market price">
            <div className="flex flex-wrap items-end justify-between gap-4">
              <div>
                <p className="label">{settled ? "Last YES market price before settlement" : "YES market price, from the last cleared batch"}</p>
                <p className="mt-1 flex items-baseline gap-3">
                  <span ref={priceRef} className="num rounded-sm px-1 text-[56px] leading-none sm:text-[72px]">
                    {cents(m.price_yes)}
                  </span>
                  {history.data && history.data.length > 1 && (
                    <span className="num text-[16px]" style={{ color: change >= 0 ? "var(--yes)" : "var(--no)" }} title="Change since the start of the chart below">
                      {change >= 0 ? "+" : "−"}
                      {Math.abs(change * 100).toFixed(1)}¢
                    </span>
                  )}
                </p>
                <p className="mt-2 max-w-[46ch] text-[13px] leading-snug text-muted">
                  {m.invalid?.terms === "closing_average"
                    ? "Pays 1 if YES, 0 if NO. If INVALID, it pays about this price (averaged over the hours before trading ends), so the price reads as the chance of YES."
                    : "Pays 1 if YES, 0 if NO, 0.50 if INVALID, so the price reflects P(YES) + ½·P(INVALID)."}
                </p>
              </div>
              <div className="grid min-w-[220px] gap-2">
                <div className="flex justify-between text-[14px]">
                  <span style={{ color: "var(--yes)" }}>YES {cents(m.price_yes)}</span>
                  <span style={{ color: "var(--no)" }}>NO {cents(1 - m.price_yes)}</span>
                </div>
                <YesNoBar p={m.price_yes} height={8} />
              </div>
            </div>
            <div className="mt-5">{history.data ? <PriceChart points={history.data} current={m.price_yes} /> : <Skeleton className="h-[200px]" />}</div>
            <div className="mt-5 grid grid-cols-2 gap-5 border-t border-line pt-5 sm:grid-cols-4">
              <Stat label="Traded" value={`${usdCompact(m.volume)} ${CASH}`} sub={`${m.trades} fills`} />
              <Stat label="Liquidity (b)" value={`${usdCompact(m.b)} ${CASH}`} sub="Depth of the market maker" />
              <Stat label="Creator's most loss" value={`${usd(worstCaseLoss(m.b, m.initial_price_bps / 10_000))} ${CASH}`} sub="Fixed before it opened" />
              <Stat label="Batch length" value={`${m.batch_slots} slots`} sub={`About ${duration(slotsToSeconds(m.batch_slots))}`} />
            </div>
          </section>
          {!wide && trade}
          <RecentTrades market={m.address} title={headline(m, { timeZone: times.zone })} />
          <OpenBatch m={m} batches={batches} />
          {m.rule_kind === "pyth_price" && m.opened === false && !neverOpened(m, Date.now() / 1000) && (
            <section className="card p-5 sm:p-6" aria-labelledby="opening">
              <h2 id="opening" className="text-[24px]">
                Not open yet
              </h2>
              <p className="mt-2 text-[15px] text-soft">
                A price market opens once its witnesses show the token trades enough and a fresh opening price is recorded. Anyone can run those checks; the creator then opens it.
              </p>
              <div className="mt-4">
                <PriceOpening address={m.address} onOpened={reload} />
              </div>
            </section>
          )}
          {m.rule_kind === "pyth_price" && <PriceFacts m={m} />}
          {m.rule_kind === "web_proof" && <SourcesPanel m={m} />}
          {m.rule_kind === "web_proof" && <EvidencePanel m={m} slot={slot} />}
          <WarningsPanel m={m} />
          {m.rule_kind === "web_proof" && <TrustPanel m={m} />}
          <HowItSettles m={m} />
          <RulesAsCode m={m} />
          {m.rule_kind === "web_proof" && <SettleExamples m={m} />}
          <RecentBatches batches={batches} />
        </div>
        {wide && trade}
      </div>
    </div>
  );
}

function TradeColumn({ m, batches, pos, holdings, usdc, unclaimed, pending, reload, onPlaced, progress, setTracked, seen }: {
  m: MarketView;
  batches: BatchView[];
  pos: PortfolioView["positions"][number] | null;
  holdings: { yes: number; no: number } | null;
  usdc: number | null;
  unclaimed: PortfolioView["unclaimed"] | null;
  pending: Array<PendingOrderEntry & { optimistic?: boolean }>;
  reload: () => void;
  onPlaced: (o: JustPlaced) => void;
  progress: Progress[];
  setTracked: Dispatch<SetStateAction<TrackedOrder[]>>;
  seen: Record<string, Seen>;
}) {
  const { hold } = useBalances();
  const stages = progress.map((p) => `${p.t.id}:${p.stage}`).join(",");
  const ids = useRef<string[]>([]);
  ids.current = progress.map((p) => p.t.id);
  // The header balance shows "updating" until every order here has landed.
  useEffect(() => {
    for (const p of progress) hold(p.t.id, p.stage !== "done");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stages, hold]);
  useEffect(() => () => ids.current.forEach((id) => hold(id, false)), [hold]);
  // Delivered: read the wallet's position again shortly (the stream usually does it first).
  useEffect(() => {
    if (!progress.some((p) => p.stage === "landing")) return;
    const t = setTimeout(reload, 1_200);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stages]);
  // A finished order stays a few seconds, then goes.
  useEffect(() => {
    if (!progress.some((p) => p.stage === "done")) return;
    const t = setTimeout(() => setTracked((list) => list.filter((x) => !(seen[x.id]?.done !== undefined && Date.now() - seen[x.id].done! >= DONE_MS))), DONE_MS + 50);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stages]);
  const dismiss = (id: string) => {
    hold(id, false);
    setTracked((list) => list.filter((x) => x.id !== id));
  };
  return (
        <aside className="grid min-w-0 grid-cols-1 gap-6 lg:col-span-4" aria-label="Trade">
          <SettlePanel m={m} position={pos} onDone={reload} />
          <OrderTicket m={m} batches={batches} holdings={holdings} usdc={usdc} onPlaced={onPlaced} />
          <TradeProgressList m={m} progress={progress} onDismiss={dismiss} onClaimed={reload} />
          <PendingList m={m} pending={pending} />
          {unclaimed && <ClaimList m={m} unclaimed={unclaimed} onDone={reload} />}
          <CompleteSets m={m} position={holdings} onDone={reload} />
        </aside>
  );
}

function useWide(query = "(min-width: 1024px)") {
  const [wide, setWide] = useState(() => typeof window !== "undefined" && window.matchMedia(query).matches);
  useEffect(() => {
    const mq = window.matchMedia(query);
    const on = () => setWide(mq.matches);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [query]);
  return wide;
}

/** Orders on their way, as words: "+10 YES on the way; 5 NO being sold" (null when none). */
function comingWords(way: ReturnType<typeof onTheWay>): string | null {
  const fmt = (n: number) => (n / 1e6).toLocaleString("en-US", { maximumFractionDigits: 2 });
  const buying = [way.buying.yes ? `+${fmt(way.buying.yes)} YES` : null, way.buying.no ? `+${fmt(way.buying.no)} NO` : null].filter(Boolean).join(", ");
  const selling = [way.selling.yes ? `${fmt(way.selling.yes)} YES` : null, way.selling.no ? `${fmt(way.selling.no)} NO` : null].filter(Boolean).join(", ");
  const parts = [buying ? `${buying} on the way` : null, selling ? `${selling} being sold` : null].filter(Boolean);
  return parts.length ? parts.join("; ") : null;
}
