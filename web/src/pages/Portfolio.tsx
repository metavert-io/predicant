import { Drop, Wallet } from "@phosphor-icons/react";
import { useEffect, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { pnlColor, PortfolioHistory, useWalletHistory } from "../components/PortfolioHistory";
import { marketLink, parsePosSort, PositionsSection, PositionsTab, posSortParam } from "../components/PortfolioPositions";
import { ErrorNote, Skeleton, Stat } from "../components/bits";
import { useTx } from "../components/tx";
import { usePortfolioUpdates } from "../components/MyPosition";
import { REDEEM_PER_TX } from "../lib/actions";
import { useLoad } from "../lib/data";
import { OWN_POSITIONS } from "../lib/listing";
import { cents, shares, signedPct, signedUsd, usd } from "../lib/format";
import { groupPositions } from "../lib/positiongroups";
import { headline } from "../lib/render";
import { useTimeZone } from "../lib/timezone";
import type { MarketView } from "../lib/types";
import { useActor } from "../lib/wallet";
import { useBalances } from "../lib/balances";
import { CASH, HAS_FAUCET } from "../lib/cash";

export function PortfolioPage() {
  const actor = useActor();
  const { zone } = useTimeZone();
  const portfolio = useLoad(actor.address ? (s) => s.portfolio(actor.address!) : null, [actor.address], { market: "*" });
  // Every market, also those the lists leave out (test markets, old INVALID ones): your own
  // positions in them still show here, with their value, and can be redeemed (lib/listing.ts).
  const markets = useLoad((s) => s.listMarkets(OWN_POSITIONS), [], { market: "*" });
  const { run, busy } = useTx();
  const { pnl, reload: reloadBalances } = useBalances();
  // The tab and the sort live in the URL (?positions=past, ?sort=worth-desc), left out at their defaults.
  const [params, setParams] = useSearchParams();
  const tab: PositionsTab = params.get("positions") === "past" ? "past" : "open";
  const sort = parsePosSort(params.get("sort"));
  const setParam = (k: string, v: string | null) =>
    setParams(
      (p) => {
        const n = new URLSearchParams(p);
        if (v) n.set(k, v);
        else n.delete(k);
        return n;
      },
      { preventScrollReset: true, replace: true },
    );
  const [bump, setBump] = useState(0);
  // One read of the wallet's history for the Past tab and the record below (gateway only: null without one).
  const history = useWalletHistory(actor.address ?? null, bump);
  // Opening the portfolio marks new results that pay nothing as seen (the badge drops them);
  // they stay marked "New" for this visit. One that settles while the page is open is seen here too.
  const { updates, refresh: refreshMine, markResultsSeen } = usePortfolioUpdates();
  const [fresh, setFresh] = useState<{ owner: string; set: Set<string> } | null>(null);
  useEffect(() => {
    const owner = actor.address;
    if (!owner || !updates) return;
    if (fresh?.owner === owner && updates.results.length === 0) return;
    const seenNow = markResultsSeen();
    setFresh((prev) => ({ owner, set: new Set([...(prev?.owner === owner ? prev.set : []), ...seenNow]) }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [actor.address, updates, markResultsSeen]);
  const freshSet = fresh?.owner === actor.address ? fresh.set : new Set<string>();
  const byAddr = useMemo(() => new Map<string, MarketView>((markets.data?.markets ?? []).map((m) => [m.address, m])), [markets.data]);
  const data = portfolio.data;
  const groups = useMemo(
    () =>
      groupPositions({
        positions: data?.positions ?? [],
        markets: byAddr,
        history: history.data?.markets,
        pnl: pnl?.markets,
        now: Date.now() / 1000,
        titleOf: (k, t) => {
          const m = byAddr.get(k);
          return m ? headline(m, { timeZone: zone }) : t;
        },
      }),
    [data, byAddr, history.data, pnl, zone],
  );

  if (!actor.address) {
    return (
      <div className="wrap py-16">
        <div className="card max-w-[640px] p-8">
          <Wallet size={28} style={{ color: "var(--p-accent)" }} aria-hidden />
          <h1 className="mt-4 text-[36px]">Your portfolio</h1>
          <p className="mt-3 text-soft">Connect a Solana wallet to see your positions, orders waiting for delivery, and winnings ready to redeem. Phantom, Solflare and Backpack all work.</p>
          <button type="button" className="btn btn--primary mt-6" onClick={actor.connect}>
            Connect wallet
          </button>
        </div>
      </div>
    );
  }

  const positions = data?.positions ?? [];
  const open = positions.filter((p) => p.status !== "settled");
  const settled = positions.filter((p) => p.status === "settled");
  const value = open.reduce((a, p) => {
    const m = byAddr.get(p.market);
    return a + (m ? p.yes * m.price_yes + p.no * (1 - m.price_yes) : 0);
  }, 0);
  const redeemable = settled.reduce((a, p) => a + p.redeemable, 0);
  const reload = () => {
    reloadBalances();
    portfolio.reload();
    markets.reload();
    setBump((b) => b + 1);
    refreshMine();
  };
  // Every settled position that pays something, redeemable in one go (REDEEM_PER_TX to a transaction).
  const redeemables = groups.redeem.map((r) => r.position).filter((p) => byAddr.has(p.market));
  const redeemAllTotal = redeemables.reduce((a, p) => a + p.redeemable, 0);
  const redeemAllTxs = Math.ceil(redeemables.length / REDEEM_PER_TX);

  return (
    <div className="wrap pb-8 pt-10">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <h1 className="text-[40px] sm:text-[56px]">Your portfolio</h1>
        {HAS_FAUCET && (
          <Link to="/faucet" className="btn btn--secondary">
            <Drop size={16} aria-hidden /> Faucet
          </Link>
        )}
      </div>

      {portfolio.error && !data ? (
        <div className="mt-8">
          <ErrorNote error={portfolio.error} onRetry={reload} />
        </div>
      ) : !data ? (
        <Skeleton className="mt-8 h-[300px]" />
      ) : (
        <>
          <div className="card mt-8 grid grid-cols-2 gap-6 p-6 md:grid-cols-3 xl:grid-cols-5">
            <Stat label={`${CASH} in wallet`} value={usd(data.usdc)} />
            <Stat label="Open positions, at today's prices" value={`${usd(value)}`} sub={`${open.length} market${open.length === 1 ? "" : "s"}`} />
            <Stat label="Ready to redeem" value={usd(redeemable)} sub={(() => {
              const k = settled.filter((p) => p.redeemable > 0).length;
              return `${k} settled market${k === 1 ? "" : "s"}`;
            })()} />
            <Stat label="Waiting for delivery" value={String(data.unclaimed.length)} sub="Cleared orders" />
            {pnl && (
              <Stat
                label="Gain or loss, all markets"
                value={
                  <span style={{ color: pnlColor(pnl.pnl) }}>
                    {signedUsd(pnl.pnl)}
                    {pnl.pnl_pct !== null && <span className="ml-1 text-[0.7em]">({signedPct(pnl.pnl_pct)})</span>}
                  </span>
                }
                sub={`Spent ${usd(pnl.cost)}, got back ${usd(pnl.received)}, holding ${usd(pnl.value)}`}
              />
            )}
          </div>

          {data.pending.length > 0 && <PendingOrders pending={data.pending} byAddr={byAddr} />}

          {data.unclaimed.length > 0 && (
            <section className="mt-10" aria-labelledby="unclaimed">
              <h2 id="unclaimed" className="text-[28px]">
                Orders waiting for delivery
              </h2>
              <p className="mt-2 text-soft">These batches have cleared. Keepers push the shares or refunds to you; claim one yourself if it is taking a while.</p>
              <div className="mt-4 grid gap-3">
                {data.unclaimed.map((u) => {
                  const m = byAddr.get(u.market);
                  // An older gateway may send only the batch and index: the market page fills in the rest.
                  const o = u.order;
                  return (
                    <div key={`${u.market}-${u.batch_id}-${o?.index ?? u.index ?? "?"}`} className="card flex flex-wrap items-center justify-between gap-4 p-5">
                      <div className="min-w-0">
                        <Link className="link text-[17px]" to={`/m/${u.market}`}>
                          {m ? headline(m, { timeZone: zone }) : u.title}
                        </Link>
                        <p className="mt-1 text-[14px] text-soft">
                          {!o
                            ? `${(u.state ?? "filled") === "excluded" ? "Refund" : "Order"} from batch #${u.batch_id}, on its way to your wallet.`
                            : o.state === "excluded"
                              ? `Left out of batch #${u.batch_id}: your ${o.action === "buy" ? CASH : "shares"} come back in full.`
                              : `${o.action === "buy" ? "Bought" : "Sold"} ${shares(o.shares)} ${o.side.toUpperCase()} in batch #${u.batch_id}${u.price !== null ? ` at ${cents(u.price)}` : ""}.`}
                        </p>
                      </div>
                      {o ? (
                        <button
                          type="button"
                          className="btn btn--secondary btn--sm"
                          disabled={busy || !m}
                          onClick={async () => {
                            if (!m) return;
                            const r = await run(
                              { type: "claim", payer: actor.address!, market: m, batchId: u.batch_id, index: o.index, owner: o.owner, side: o.side },
                              { success: "Delivered to your wallet" },
                            );
                            if (r) reload();
                          }}
                        >
                          Claim now
                        </button>
                      ) : (
                        <Link to={`/m/${u.market}`} className="btn btn--secondary btn--sm">
                          Open market
                        </Link>
                      )}
                    </div>
                  );
                })}
              </div>
            </section>
          )}

          <PositionsSection
            groups={groups}
            tab={tab}
            onTab={(t) => setParam("positions", t === "open" ? null : t)}
            sort={sort}
            onSort={(s) => setParam("sort", posSortParam(s))}
            pnl={pnl}
            fresh={freshSet}
            hasHistory={!!history.data}
            action={(r) => {
              const p = r.position;
              const m = r.market;
              if (r.group !== "redeem" || !m) return marketLink(r);
              return (
                <button
                  type="button"
                  className="btn btn--primary btn--sm btn--shimmer"
                  disabled={busy}
                  onClick={async () => {
                    const res = await run({ type: "redeem", owner: actor.address!, market: m, yes: BigInt(p.yes), no: BigInt(p.no) }, { success: `Redeemed ${usd(p.redeemable)} ${CASH}` });
                    if (res) reload();
                  }}
                >
                  Redeem {usd(p.redeemable)}
                </button>
              );
            }}
            redeemAll={
              redeemables.length >= 2 && (
                <button
                  type="button"
                  className="btn btn--primary btn--shimmer max-sm:w-full"
                  disabled={busy}
                  title={redeemAllTxs > 1 ? `${redeemables.length} markets in ${redeemAllTxs} transactions, signed together` : `${redeemables.length} markets in one transaction`}
                  data-testid="redeem-all"
                  onClick={async () => {
                    const r = await run(
                      { type: "redeem_many", owner: actor.address!, items: redeemables.map((p) => ({ market: byAddr.get(p.market)!, yes: BigInt(p.yes), no: BigInt(p.no) })) },
                      { success: `Redeemed ${usd(redeemAllTotal)} ${CASH} from ${redeemables.length} markets` },
                    );
                    if (r) reload();
                  }}
                >
                  Redeem all · {usd(redeemAllTotal)} {CASH}
                </button>
              )
            }
          />

          <PortfolioHistory history={history} fresh={freshSet} />
        </>
      )}
    </div>
  );
}


/** Orders in a batch that hasn't cleared yet: they're working, not lost. */
function PendingOrders({ pending, byAddr }: { pending: Array<{ market: string; title: string; batch_id: number; order: { side: "yes" | "no"; action: "buy" | "sell"; shares: number } }>; byAddr: Map<string, MarketView> }) {
  const rows = pending;
  const { zone } = useTimeZone();
  return (
    <section className="mt-10" aria-labelledby="pending" aria-live="polite">
      <h2 id="pending" className="flex items-center gap-3 text-[28px]">
        Orders in progress <span className="live-dot" aria-hidden />
      </h2>
      <p className="mt-2 text-soft">These are in a batch that hasn't cleared yet. It clears within a few seconds of closing; then the shares or a refund come to your wallet.</p>
      <div className="mt-4 grid gap-3">
        {rows.map((u) => {
          const m = byAddr.get(u.market);
          const o = u.order;
          return (
            <div key={`${u.market}-${u.batch_id}-${o.action}-${o.side}-${o.shares}`} className="card flex flex-wrap items-center justify-between gap-4 p-5">
              <div className="min-w-0">
                <Link className="link text-[17px]" to={`/m/${u.market}`}>
                  {m ? headline(m, { timeZone: zone }) : u.title}
                </Link>
                <p className="mt-1 text-[14px] text-soft">
                  {o.action === "buy" ? "Buying" : "Selling"} {shares(o.shares)} {o.side.toUpperCase()} in batch #{u.batch_id}: waiting for it to clear.
                </p>
              </div>
              <span className="inline-flex items-center gap-2 text-[14px]" style={{ color: "var(--p-accent)" }}>
                <span className="live-dot live-dot--sm" style={{ background: "var(--p-accent)" }} aria-hidden /> Working
              </span>
            </div>
          );
        })}
      </div>
    </section>
  );
}
