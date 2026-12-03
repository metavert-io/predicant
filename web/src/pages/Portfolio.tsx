import { Drop, Wallet } from "@phosphor-icons/react";
import { Link } from "react-router";
import { ErrorNote, Skeleton, Stat } from "../components/bits";
import { useTx } from "../components/tx";
import { marketTradingEnd } from "../lib/constants";
import { useLoad } from "../lib/data";
import { cents, shares, signedPct, signedUsd, usd } from "../lib/format";
import { headline } from "../lib/render";
import type { MarketView } from "../lib/types";
import { useActor } from "../lib/wallet";
import { useBalances } from "../lib/balances";
import { CASH, HAS_FAUCET } from "../lib/cash";

export function PortfolioPage() {
  const actor = useActor();
  const portfolio = useLoad(actor.address ? (s) => s.portfolio(actor.address!) : null, [actor.address], { market: "*" });
  const markets = useLoad((s) => s.listMarkets({}), [], { market: "*" });
  const { run, busy } = useTx();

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

  const byAddr = new Map<string, MarketView>((markets.data?.markets ?? []).map((m) => [m.address, m]));
  const data = portfolio.data;
  const positions = data?.positions ?? [];
  const open = positions.filter((p) => p.status !== "settled");
  const settled = positions.filter((p) => p.status === "settled");
  const value = open.reduce((a, p) => {
    const m = byAddr.get(p.market);
    return a + (m ? p.yes * m.price_yes + p.no * (1 - m.price_yes) : 0);
  }, 0);
  const redeemable = settled.reduce((a, p) => a + p.redeemable, 0);
  const { pnl, reload: reloadBalances } = useBalances();
  const pnlBy = new Map((pnl?.markets ?? []).map((r) => [r.market, r]));
  const pnlColor = (n: number) => (n > 0 ? "var(--yes)" : n < 0 ? "var(--no)" : "var(--soft)");
  const reload = () => {
    reloadBalances();
    portfolio.reload();
    markets.reload();
  };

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
                          {m ? headline(m) : u.title}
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

          <section className="mt-10" aria-labelledby="positions">
            <h2 id="positions" className="text-[28px]">
              Positions
            </h2>
            {positions.length === 0 ? (
              <div className="card mt-4 p-6">
                <p className="text-soft">No positions yet. Pick a market and buy YES or NO; your shares land here when the batch clears.</p>
                <Link to="/" className="btn btn--secondary mt-4">
                  See open markets
                </Link>
              </div>
            ) : (
              <div className="card mt-4 overflow-x-auto">
                <table className="w-full min-w-[640px] text-left text-[15px]">
                  <thead>
                    <tr className="text-[13px] text-muted">
                      <th className="px-5 py-3 font-medium">Market</th>
                      <th className="px-3 py-3 font-medium">YES</th>
                      <th className="px-3 py-3 font-medium">NO</th>
                      <th className="px-3 py-3 font-medium">Now worth</th>
                      {pnl && <th className="px-3 py-3 font-medium">Gain or loss</th>}
                      <th className="px-5 py-3 text-right font-medium"> </th>
                    </tr>
                  </thead>
                  <tbody>
                    {[...open, ...settled].map((p) => {
                      const m = byAddr.get(p.market);
                      const worth = p.status === "settled" ? p.redeemable : m ? p.yes * m.price_yes + p.no * (1 - m.price_yes) : 0;
                      return (
                        <tr key={p.market} className="border-t border-line">
                          <td className="max-w-[420px] px-5 py-3.5">
                            <Link className="link" to={`/m/${p.market}`}>
                              {m ? headline(m) : p.title}
                            </Link>
                            <p className="mt-0.5 text-[13px] text-muted">
                              {p.status === "settled" ? `Settled ${p.outcome.toUpperCase()}` : m ? `YES at ${cents(m.price_yes)}` : ""}
                            </p>
                          </td>
                          <td className="num px-3 py-3.5" style={{ color: p.yes ? "var(--yes)" : "var(--p-muted)" }}>
                            {shares(p.yes)}
                          </td>
                          <td className="num px-3 py-3.5" style={{ color: p.no ? "var(--no)" : "var(--p-muted)" }}>
                            {shares(p.no)}
                          </td>
                          <td className="num px-3 py-3.5">{usd(worth)}</td>
                          {pnl && (
                            <td className="num px-3 py-3.5" style={{ color: pnlColor(pnlBy.get(p.market)?.pnl ?? 0) }}>
                              {pnlBy.has(p.market) ? signedUsd(pnlBy.get(p.market)!.pnl) : "–"}
                            </td>
                          )}
                          <td className="px-5 py-3.5 text-right">
                            {p.status === "settled" && p.redeemable > 0 && m ? (
                              <button
                                type="button"
                                className="btn btn--primary btn--sm"
                                disabled={busy}
                                onClick={async () => {
                                  const r = await run({ type: "redeem", owner: actor.address!, market: m, yes: BigInt(p.yes), no: BigInt(p.no) }, { success: `Redeemed ${usd(p.redeemable)} ${CASH}` });
                                  if (r) reload();
                                }}
                              >
                                Redeem {usd(p.redeemable)}
                              </button>
                            ) : (
                              <Link className="btn btn--secondary btn--sm" to={`/m/${p.market}`}>
                                {m && m.status === "trading" && marketTradingEnd(m) > Date.now() / 1000 ? "Trade" : "See market"}
                              </Link>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
}
