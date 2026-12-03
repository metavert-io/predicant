import { CheckCircle, Heartbeat, Warning, WarningOctagon } from "@phosphor-icons/react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { ErrorNote, ExplorerLink, Skeleton, Stat } from "../components/bits";
import { config } from "../lib/config";
import { useData } from "../lib/data";
import { ago, buckets, count, HealthDetail, PROCESS_NAMES } from "../lib/health";
import { pollVisible } from "../lib/visible";

const short = (a: string) => `${a.slice(0, 4)}…${a.slice(-4)}`;
const clock = (ts: number) => new Date(ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** Credits per 10 minutes over the last day: one series, bars on a shared baseline, a readout on hover. */
function CreditsChart({ data, now }: { data: HealthDetail["rpc"]["series"]; now: number }) {
  const bars = useMemo(() => buckets(data, now), [data, now]);
  const [hover, setHover] = useState<number | null>(null);
  const max = Math.max(1, ...bars.map((b) => b.credits));
  const W = 720;
  const H = 140;
  const step = W / bars.length;
  const shown = hover == null ? null : bars[hover];
  return (
    <figure className="mt-5" aria-label="RPC credits per 10 minutes, last 24 hours">
      <div className="mb-2 flex items-baseline justify-between gap-3 text-[13px] text-muted">
        <span>Credits per 10 minutes, last 24 hours</span>
        <span className="num text-soft" aria-live="polite">
          {shown ? `${clock(shown.ts)}–${clock(shown.ts + 600)}: ${shown.credits.toLocaleString("en-US")} credits` : `peak ${max.toLocaleString("en-US")}`}
        </span>
      </div>
      {/* Fixed height whatever the width; the axis labels are HTML so they keep the page's text size. */}
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" className="block h-[140px] w-full" role="img" onMouseLeave={() => setHover(null)}>
        <line x1={0} x2={W} y1={H} y2={H} stroke="var(--line-strong)" strokeWidth={1} vectorEffect="non-scaling-stroke" />
        <line x1={0} x2={W} y1={4} y2={4} stroke="var(--line)" strokeWidth={1} strokeDasharray="2 4" vectorEffect="non-scaling-stroke" />
        {bars.map((b, i) => {
          const h = b.credits === 0 ? 0 : Math.max(2, (b.credits / max) * (H - 6));
          return (
            <g key={b.ts} onMouseEnter={() => setHover(i)}>
              {/* The hit area is the whole column, wider and taller than the mark. */}
              <rect x={i * step} y={0} width={step} height={H} fill="transparent" />
              {h > 0 && (
                <rect x={i * step + 0.5} y={H - h} width={Math.max(1, step - 1)} height={h} rx={1} fill={hover === i ? "var(--color-ink)" : "var(--color-accent)"} />
              )}
            </g>
          );
        })}
      </svg>
      <div className="mt-1.5 flex justify-between text-[12px] text-muted">
        {[0, 48, 96, 143].map((i) => (
          <span key={i}>{clock(bars[i].ts)}</span>
        ))}
      </div>
    </figure>
  );
}

function IssueRow({ level, text }: { level: "critical" | "warning"; text: string }) {
  const critical = level === "critical";
  return (
    <li className="flex gap-3 border-t border-line py-3 first:border-t-0 first:pt-0">
      {critical ? <WarningOctagon size={20} weight="fill" className="mt-0.5 shrink-0 text-no" aria-hidden /> : <Warning size={20} weight="fill" className="mt-0.5 shrink-0 text-accent" aria-hidden />}
      <p className="text-[15px] leading-relaxed">
        <span className={`mr-2 text-[13px] font-medium uppercase tracking-wide ${critical ? "text-no" : "text-accent"}`}>{critical ? "Critical" : "Warning"}</span>
        {text}
      </p>
    </li>
  );
}

export function HealthPage() {
  const { gateway } = useData();
  const [h, setH] = useState<HealthDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(async () => {
    if (!config.gatewayUrl) return;
    try {
      const r = await fetch(`${config.gatewayUrl}/v1/health/detail`);
      if (!r.ok) throw new Error(`The gateway answered ${r.status}.`);
      setH((await r.json()) as HealthDetail);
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

  const plan = h?.rpc.plan;
  const share = plan && plan.credits_month > 0 && h ? h.rpc.projected_month_credits / plan.credits_month : null;

  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[820px]">
        <p className="label flex items-center gap-2">
          <Heartbeat size={16} aria-hidden /> Health
        </p>
        <h1 className="mt-3 text-[40px] leading-[1.05] sm:text-[56px]">How this deployment is running</h1>
        <p className="mt-4 text-[18px] leading-relaxed text-soft">
          RPC use against the plan, whether the keeper, market maker, swarm and index are finishing their work, markets that closed without settling, and the operators&apos; SOL.
          Settlement itself never depends on this server: anyone can run a keeper.
        </p>
      </header>

      {!config.gatewayUrl || gateway === "none" ? (
        <div className="card mt-10 p-6">
          <p className="text-[18px]">Health comes from a gateway, and this app runs without one.</p>
          <p className="mt-2 text-soft">
            Read <span className="num">GET /v1/health/detail</span> on any gateway.
          </p>
        </div>
      ) : error && !h ? (
        <div className="mt-10">
          <ErrorNote error={error} onRetry={() => void load()} />
        </div>
      ) : !h ? (
        <Skeleton className="mt-10 h-[560px]" />
      ) : (
        <>
          <section className="card mt-10 p-5 sm:p-6" aria-labelledby="issues">
            <h2 id="issues" className="flex items-center gap-2 text-[24px]">
              {h.issues.length === 0 ? (
                <>
                  <CheckCircle size={22} weight="fill" className="text-yes" aria-hidden /> Nothing needs attention
                </>
              ) : (
                <>
                  {h.issues.length} {h.issues.length === 1 ? "issue" : "issues"} now
                </>
              )}
            </h2>
            {h.issues.length > 0 && (
              <ul className="mt-4">
                {h.issues.map((i) => (
                  <IssueRow key={`${i.area}:${i.text}`} level={i.level} text={i.text} />
                ))}
              </ul>
            )}
          </section>

          <section className="card mt-6 p-5 sm:p-6" aria-labelledby="rpc">
            <h2 id="rpc" className="text-[24px]">
              RPC use
            </h2>
            <div className="mt-4 grid grid-cols-2 gap-5 lg:grid-cols-4">
              <Stat label="Credits, last hour" value={<span className="num">{count(h.rpc.last_hour.credits)}</span>} sub={`${count(h.rpc.last_hour.calls)} calls`} />
              <Stat label="Credits, last 24 h" value={<span className="num">{count(h.rpc.last_24h.credits)}</span>} sub={`${count(h.rpc.last_24h.calls)} calls`} />
              <Stat
                label="A month at this rate"
                value={<span className="num">{count(h.rpc.projected_month_credits)}</span>}
                sub={plan ? `${share != null ? `${Math.round(share * 100)}% of` : "of"} ${plan.name ?? "the plan"}'s ${count(plan.credits_month)}` : "no plan set"}
              />
              <Stat label="Refused, last hour" value={<span className={`num ${h.rpc.last_hour.limited > 0 ? "text-no" : ""}`}>{h.rpc.last_hour.limited}</span>} sub="rate limit or used-up plan" />
            </div>
            {share != null && (
              <div className="mt-5" aria-hidden>
                <div className="h-2 overflow-hidden rounded-full bg-raised">
                  <div className={`h-full rounded-full ${share > 1 ? "bg-no" : share > 0.7 ? "bg-accent" : "bg-yes"}`} style={{ width: `${Math.min(100, share * 100)}%` }} />
                </div>
              </div>
            )}
            <CreditsChart data={h.rpc.series} now={h.now} />
            <div className="mt-6 overflow-x-auto">
              <table className="w-full min-w-[560px] text-[15px]">
                <caption className="sr-only">RPC calls and credits by process and method, last 24 hours</caption>
                <thead>
                  <tr className="text-[13px] text-muted">
                    <th className="pb-2 text-left font-medium">Process and method</th>
                    <th className="pb-2 pr-4 text-right font-medium">Calls, 24 h</th>
                    <th className="pb-2 pr-4 text-right font-medium">Credits, 24 h</th>
                    <th className="pb-2 text-right font-medium">Credits, last hour</th>
                  </tr>
                </thead>
                <tbody>
                  {h.rpc.by_process.map((p) => (
                    <ProcessRows key={p.name} p={p} />
                  ))}
                </tbody>
              </table>
            </div>
            <p className="mt-3 text-[13px] text-muted">
              Measured over the last {ago(h.rpc.measured_secs)}. {h.rpc.pricing}
            </p>
          </section>

          <section className="card mt-6 p-5 sm:p-6" aria-labelledby="processes">
            <h2 id="processes" className="text-[24px]">
              Processes
            </h2>
            {!h.reports_configured && <p className="mt-2 text-[15px] text-muted">Only the gateway reports here; the others need PREDICANT_HEALTH_DIR.</p>}
            <ul className="mt-3 grid gap-0 text-[15px]">
              {h.processes.map((p) => {
                const sinceOk = p.last_ok_ts ? h.now - p.last_ok_ts : null;
                const failing = p.last_error_ts != null && (p.last_ok_ts == null || p.last_error_ts > p.last_ok_ts);
                return (
                  <li key={p.name} className="grid gap-1 border-t border-line py-3 sm:grid-cols-[200px_1fr] sm:gap-4">
                    <span className="flex items-center gap-2">
                      <span className={`inline-block h-2 w-2 rounded-full ${!p.reporting || failing ? "bg-no" : "bg-yes"}`} aria-hidden />
                      {PROCESS_NAMES[p.name] ?? p.name}
                    </span>
                    <span className="text-soft">
                      {!p.reporting
                        ? `Stopped reporting ${ago(h.now - p.updated_ts)} ago.`
                        : sinceOk != null
                          ? `Finished a pass ${ago(sinceOk)} ago.`
                          : "No finished pass yet."}{" "}
                      <span className="text-muted">Up {ago(h.now - p.started_ts)}.</span>
                      {p.last_error && p.last_error_ts && (
                        <span className={`mt-1 block text-[14px] ${failing ? "text-no" : "text-muted"}`}>
                          Last error {ago(h.now - p.last_error_ts)} ago: {p.last_error}
                        </span>
                      )}
                    </span>
                  </li>
                );
              })}
            </ul>
          </section>

          <div className="mt-6 grid gap-6 lg:grid-cols-2">
            <section className="card p-5 sm:p-6" aria-labelledby="markets-late">
              <h2 id="markets-late" className="text-[24px]">
                Closed, not settled
              </h2>
              {h.markets.overdue.length === 0 ? (
                <p className="mt-3 text-[15px] text-soft">Every market that closed more than ten minutes ago has settled.</p>
              ) : (
                <ul className="mt-3 grid text-[15px]">
                  {h.markets.overdue.map((m) => (
                    <li key={m.address} className="border-t border-line py-3">
                      <Link className="link" to={`/m/${m.address}`}>
                        {m.title}
                      </Link>
                      <span className={`mt-1 block text-[14px] ${m.invalid_possible ? "text-no" : "text-muted"}`}>
                        Closed {ago(m.late_secs)} ago{m.invalid_possible ? "; its readings are missing and anyone can settle it INVALID." : "."}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
              <p className="mt-4 text-[13px] text-muted">
                Chain slot {h.chain.slot.toLocaleString("en-US")}; trade history at {h.chain.indexed_slot.toLocaleString("en-US")} ({h.chain.lag_slots.toLocaleString("en-US")} behind).
              </p>
            </section>

            <section className="card p-5 sm:p-6" aria-labelledby="wallets">
              <h2 id="wallets" className="text-[24px]">
                Operator wallets
              </h2>
              {h.wallets.length === 0 ? (
                <p className="mt-3 text-[15px] text-soft">No wallets are being watched yet; balances appear within a couple of minutes of a restart.</p>
              ) : (
                <ul className="mt-3 grid text-[15px]">
                  {h.wallets.map((w) => {
                    const low = w.sol != null && w.sol < w.low_sol;
                    return (
                      <li key={w.address} className="flex flex-wrap items-baseline justify-between gap-3 border-t border-line py-2.5">
                        <span>
                          {PROCESS_NAMES[w.label] ?? w.label.charAt(0).toUpperCase() + w.label.slice(1)}{" "}
                          <ExplorerLink id={w.address}>
                            <span className="num text-[13px] text-muted">{short(w.address)}</span>
                          </ExplorerLink>
                        </span>
                        <span className={`num ${low ? "text-no" : "text-soft"}`}>{w.sol == null ? "–" : `${w.sol.toFixed(3)} SOL`}</span>
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
          </div>
          <p className="mt-4 text-[13px] text-muted">Checked at {clock(h.now)}. Refreshes every 30 seconds.</p>
        </>
      )}
    </div>
  );
}

function ProcessRows({ p }: { p: HealthDetail["rpc"]["by_process"][number] }) {
  return (
    <>
      <tr className="border-t border-line">
        <th scope="rowgroup" className="py-2.5 pr-4 text-left font-medium">
          {PROCESS_NAMES[p.name] ?? p.name}
        </th>
        <td className="num py-2.5 pr-4 text-right">{p.last_24h.calls.toLocaleString("en-US")}</td>
        <td className="num py-2.5 pr-4 text-right">{p.last_24h.credits.toLocaleString("en-US")}</td>
        <td className="num py-2.5 text-right">{p.last_hour.credits.toLocaleString("en-US")}</td>
      </tr>
      {p.by_method.map((m) => (
        <tr key={m.method} className="border-t border-line text-[14px] text-soft">
          <th scope="row" className="num py-1.5 pl-4 pr-4 text-left font-normal">
            {m.method}
          </th>
          <td className="num py-1.5 pr-4 text-right">{m.calls.toLocaleString("en-US")}</td>
          <td className="num py-1.5 pr-4 text-right">{m.credits.toLocaleString("en-US")}</td>
          <td className="py-1.5" />
        </tr>
      ))}
    </>
  );
}
