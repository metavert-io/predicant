import { ChartBar } from "@phosphor-icons/react";
import { ReactNode, useCallback, useEffect, useState } from "react";
import { ErrorNote, Skeleton } from "../components/bits";
import { config } from "../lib/config";
import { useData } from "../lib/data";
import { pollVisible } from "../lib/visible";

/** A distribution from GET /v1/stats. */
interface Dist {
  n: number;
  median: number | null;
  p90: number | null;
}

/** The parts of a GET /v1/stats section this page shows (docs/API.md has the whole shape). */
interface Section {
  markets: { created: number; trading: number; awaiting_result: number; settled: number; yes: number; no: number; invalid: number; invalid_rate: number | null };
  settlement: { close_to_settle_secs: Dist; close_to_first_payout_secs: Dist };
  disputes: { web_challenges: number; price_readings_replaced: number; retractions: number };
  orders: { placed: number; filled: number; refunded: number; refunds_by_reason: { limit: number; result: number; stale: number }; unique_traders: number; volume: number };
  execution: { cost_vs_pre_batch_price_bps: Dist; fee_bps: Dist };
  witnesses: { readings_paid: number; fetch_failed_share: number | null; reading_to_post_secs: Dist };
  /** not_final is missing from gateways older than the split. */
  sources: Array<{ host: string; readings: number; readable: number; not_final?: number; malformed: number; fetch_failed: number; success_rate: number | null }>;
}

export interface Stats {
  slot: number;
  known_keys: number;
  share_ours: { markets: number | null; orders: number | null; volume: number | null; witness_readings: number | null };
  ours: Section;
  others: Section;
}

const pct = (x: number | null | undefined) => (x == null ? "–" : `${(x * 100).toFixed(1)}%`);
const secs = (d: Dist) => {
  if (d.median == null) return "–";
  const m = d.median;
  const t = m >= 3600 ? `${(m / 3600).toFixed(1)} h` : m >= 60 ? `${(m / 60).toFixed(1)} min` : `${Math.round(m)} s`;
  return `${t} (n=${d.n})`;
};
/** What a source's paid readings found, in words: "12 before the result was final, 4 failed to load". */
export function sourceBreakdown(s: Section["sources"][number]): string {
  const parts: string[] = [];
  if (s.readable) parts.push(`${s.readable} read`);
  if (s.not_final) parts.push(`${s.not_final} before the result was final`);
  if (s.malformed) parts.push(`${s.malformed} unreadable`);
  if (s.fetch_failed) parts.push(`${s.fetch_failed} failed to load`);
  return parts.join(", ");
}
const bps = (d: Dist) => (d.median == null ? "–" : `${d.median.toFixed(0)} bps (n=${d.n})`);

function Row({ label, ours, others }: { label: string; ours: ReactNode; others: ReactNode }) {
  return (
    <tr className="border-t border-line align-top">
      <th scope="row" className="py-2.5 pr-4 text-left font-normal text-soft">
        {label}
      </th>
      <td className="num py-2.5 pr-4 text-right">{others}</td>
      <td className="num py-2.5 text-right text-muted">{ours}</td>
    </tr>
  );
}

export function PilotPage() {
  const { gateway } = useData();
  const [stats, setStats] = useState<Stats | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(async () => {
    if (!config.gatewayUrl) return;
    try {
      const r = await fetch(`${config.gatewayUrl}/v1/stats`);
      if (!r.ok) throw new Error(`The gateway answered ${r.status}.`);
      setStats((await r.json()) as Stats);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);
  useEffect(() => {
    void load();
    const stopPoll = pollVisible(load, 30_000);
    return () => stopPoll();
  }, [load]);

  const rows = (f: (s: Section) => ReactNode) => ({ ours: stats ? f(stats.ours) : "…", others: stats ? f(stats.others) : "…" });

  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[820px]">
        <p className="label flex items-center gap-2">
          <ChartBar size={16} aria-hidden /> Pilot
        </p>
        <h1 className="mt-3 text-[40px] leading-[1.05] sm:text-[56px]">How the pilot is going</h1>
        <p className="mt-4 text-[18px] leading-relaxed text-soft">
          Market lifecycles, time to settle and pay out, disputes, refunds, execution cost and witness reliability, from the gateway's index of the chain. Activity by our own
          demo, bot and operator keys is counted apart from everyone else's, so test traffic never reads as real use.
        </p>
      </header>

      {!config.gatewayUrl || gateway === "none" ? (
        <div className="card mt-10 p-6">
          <p className="text-[18px]">These figures come from a gateway, and this app runs without one.</p>
          <p className="mt-2 text-soft">
            Run <span className="num">predicant stats</span> against any gateway, or read <span className="num">GET /v1/stats</span>.
          </p>
        </div>
      ) : error && !stats ? (
        <div className="mt-10">
          <ErrorNote error={error} onRetry={() => void load()} />
        </div>
      ) : !stats ? (
        <Skeleton className="mt-10 h-[480px]" />
      ) : (
        <>
          <p className="mt-8 text-[15px] text-muted">
            {stats.known_keys === 0
              ? "This gateway lists no known demo or bot keys, so everything below counts as everyone else."
              : `Ours: ${pct(stats.share_ours.markets)} of markets, ${pct(stats.share_ours.orders)} of orders, ${pct(stats.share_ours.volume)} of volume (${stats.known_keys} known keys).`}
          </p>
          <section className="card mt-4 p-5 sm:p-6" aria-label="Pilot figures">
            <div className="overflow-x-auto">
              <table className="w-full text-[15px] sm:min-w-[560px]">
                <thead>
                  <tr className="text-[13px] text-muted">
                    <th className="pb-2 text-left font-medium">Measure</th>
                    <th className="pb-2 pr-4 text-right font-medium">Everyone else</th>
                    <th className="pb-2 text-right font-medium">Ours (demo, bots)</th>
                  </tr>
                </thead>
                <tbody>
                  <Row label="Markets created" {...rows((s) => s.markets.created)} />
                  <Row label="Trading / awaiting a result" {...rows((s) => `${s.markets.trading} / ${s.markets.awaiting_result}`)} />
                  <Row label="Settled YES / NO / INVALID" {...rows((s) => `${s.markets.yes} / ${s.markets.no} / ${s.markets.invalid}`)} />
                  <Row label="INVALID rate" {...rows((s) => pct(s.markets.invalid_rate))} />
                  <Row label="Close to settlement (median)" {...rows((s) => secs(s.settlement.close_to_settle_secs))} />
                  <Row label="Close to first payout (median)" {...rows((s) => secs(s.settlement.close_to_first_payout_secs))} />
                  <Row label="Challenges / replaced readings / retractions" {...rows((s) => `${s.disputes.web_challenges} / ${s.disputes.price_readings_replaced} / ${s.disputes.retractions}`)} />
                  <Row label="Orders placed / filled" {...rows((s) => `${s.orders.placed} / ${s.orders.filled}`)} />
                  <Row label="Refunded: limit / result / stale" {...rows((s) => `${s.orders.refunds_by_reason.limit} / ${s.orders.refunds_by_reason.result} / ${s.orders.refunds_by_reason.stale}`)} />
                  <Row label="Traders" {...rows((s) => s.orders.unique_traders)} />
                  <Row label="Price paid vs price before batch (median)" {...rows((s) => bps(s.execution.cost_vs_pre_batch_price_bps))} />
                  <Row label="Fee (median)" {...rows((s) => bps(s.execution.fee_bps))} />
                  <Row label="Witness readings paid" {...rows((s) => s.witnesses.readings_paid)} />
                  <Row label="Failed fetches" {...rows((s) => pct(s.witnesses.fetch_failed_share))} />
                  <Row label="Fetch to posted (median)" {...rows((s) => secs(s.witnesses.reading_to_post_secs))} />
                </tbody>
              </table>
            </div>
          </section>
          {stats.others.sources.length + stats.ours.sources.length > 0 && (
            <section className="card mt-6 p-5 sm:p-6" aria-labelledby="sources">
              <h2 id="sources" className="text-[24px]">
                Sources
              </h2>
              <ul className="mt-3 grid gap-2 text-[15px]">
                {[...stats.others.sources.map((s) => ({ ...s, who: "everyone else" })), ...stats.ours.sources.map((s) => ({ ...s, who: "ours" }))].map((s) => (
                  <li key={`${s.who}:${s.host}`} className="flex flex-wrap justify-between gap-3 border-t border-line pt-2">
                    <span className="num">{s.host}</span>
                    <span className="text-soft">
                      {s.readings} readings: {sourceBreakdown(s)}
                      {s.success_rate != null && `; ${pct(s.success_rate)} ${s.not_final ? "of the rest " : ""}readable`} <span className="text-muted">({s.who})</span>
                    </span>
                  </li>
                ))}
              </ul>
              <p className="mt-3 text-[13px] text-muted">
                Each witness is paid for one reading per market. A reading taken before a game or report was final doesn't count for or against its source; the chain
                records it the same way as a page that couldn't be read.
              </p>
            </section>
          )}
          <p className="mt-4 text-[13px] text-muted">Slot {stats.slot.toLocaleString("en-US")}. Refreshes every 30 seconds.</p>
        </>
      )}
    </div>
  );
}
