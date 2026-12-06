/** RPC budget: credits against the plan, the last day in 10-minute bars, use by process and method, and hourly history. */
import { useEffect, useMemo, useState } from "react";
import { Seg } from "../../pages/Markets";
import { Skeleton, Stat } from "../bits";
import { ago, buckets, count, HealthDetail, historySlots, normalizeHistory, processName, ProcessRpc } from "../../lib/health";
import { BarChart, clock, day, dayClock, n, NotReported, Panel, Stats } from "./parts";
import { useTimeZone } from "../../lib/timezone";

export type Range = "24h" | "7d" | "30d";

/** Projected monthly credits as a share of the plan, or null without a plan. */
export function planShare(h: HealthDetail): number | null {
  const plan = h.rpc.plan;
  return plan && plan.credits_month > 0 ? h.rpc.projected_month_credits / plan.credits_month : null;
}

export function PlanMeter({ share }: { share: number }) {
  return (
    <span className="block h-2 overflow-hidden rounded-full bg-raised" aria-hidden>
      <span className={`block h-full rounded-full ${share > 1 ? "bg-no" : share > 0.7 ? "bg-accent" : "bg-yes"}`} style={{ width: `${Math.min(100, Math.max(1, share * 100))}%` }} />
    </span>
  );
}

function ProcessRows({ p }: { p: ProcessRpc }) {
  return (
    <>
      <tr className="border-t border-line">
        <th scope="rowgroup" className="py-2.5 pr-4 text-left font-medium">
          {processName(p.name)}
        </th>
        <td className="num py-2.5 pr-4 text-right">{n(p.last_24h.calls)}</td>
        <td className="num py-2.5 pr-4 text-right">{n(p.last_24h.credits)}</td>
        <td className="num py-2.5 text-right">{n(p.last_hour.credits)}</td>
      </tr>
      {p.by_method.map((m) => (
        <tr key={m.method} className="border-t border-line text-[14px] text-soft">
          <th scope="row" className="num break-all py-1.5 pl-4 pr-4 text-left font-normal">
            {m.method}
          </th>
          <td className="num py-1.5 pr-4 text-right">{n(m.calls)}</td>
          <td className="num py-1.5 pr-4 text-right">{n(m.credits)}</td>
          <td className="py-1.5" />
        </tr>
      ))}
    </>
  );
}

function Today({ h }: { h: HealthDetail }) {
  const { zone } = useTimeZone();
  const plan = h.rpc.plan;
  const share = planShare(h);
  const bars = useMemo(() => buckets(h.rpc.series, h.now).map((b) => ({ ts: b.ts, value: b.credits })), [h.rpc.series, h.now]);
  return (
    <Panel id="h-rpc" title="Use against the plan" note={`Measured over the last ${ago(h.rpc.measured_secs)}. ${h.rpc.pricing}`}>
      <Stats>
        <Stat label="Credits, last hour" value={count(h.rpc.last_hour.credits)} sub={`${count(h.rpc.last_hour.calls)} calls`} />
        <Stat label="Credits, last 24 h" value={count(h.rpc.last_24h.credits)} sub={`${count(h.rpc.last_24h.calls)} calls`} />
        <Stat
          label="A month at this rate"
          value={count(h.rpc.projected_month_credits)}
          sub={plan ? `${share != null ? `${Math.round(share * 100)}% of` : "of"} ${plan.name ?? "the plan"}'s ${count(plan.credits_month)}` : "no plan set"}
        />
        <Stat
          label="Refused, last hour"
          value={<span className={h.rpc.last_hour.limited > 0 ? "text-no" : ""}>{h.rpc.last_hour.limited}</span>}
          sub={`by the provider (rate limit or used-up plan)${h.rpc.last_hour.fallback_limited ? `; the free fallback refused ${count(h.rpc.last_hour.fallback_limited)} more` : ""}`}
        />
      </Stats>
      {share != null && (
        <div className="mt-5">
          <PlanMeter share={share} />
        </div>
      )}
      <div className="mt-6">
        <BarChart
          bars={bars}
          label="RPC credits per 10 minutes, last 24 hours"
          caption="Credits per 10 minutes, last 24 hours"
          readout={(b) => `${clock(b.ts, zone)}–${clock(b.ts + 600, zone)}: ${n(b.value ?? 0)} credits`}
          ticks={[0, 48, 96, 143].map((i) => ({ at: i, text: clock(bars[i].ts, zone) }))}
        />
      </div>
      <div className="mt-6 -mx-1 overflow-x-auto px-1">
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
    </Panel>
  );
}

const RANGES: Array<[Range, string]> = [
  ["24h", "24 h"],
  ["7d", "7 days"],
  ["30d", "30 days"],
];

function History({ load }: { load: ((range: Range) => Promise<unknown>) | null }) {
  const { zone } = useTimeZone();
  const [range, setRange] = useState<Range>("24h");
  const [state, setState] = useState<{ range: Range; data: ReturnType<typeof normalizeHistory> | null; error: boolean } | null>(null);
  useEffect(() => {
    if (!load) return;
    let alive = true;
    load(range).then(
      (raw) => alive && setState({ range, data: normalizeHistory(raw), error: false }),
      () => alive && setState({ range, data: null, error: true }),
    );
    return () => {
      alive = false;
    };
  }, [load, range]);

  const data = state?.range === range ? state.data : null;
  const slots = useMemo(() => (data ? historySlots(data.hours, range, data.now) : []), [data, range]);
  const total = slots.reduce((a, s) => a + (s.credits ?? 0), 0);
  const covered = slots.filter((s) => s.credits != null).length;
  const byProcess = useMemo(() => {
    const out: Record<string, number> = {};
    for (const h of data?.hours ?? []) for (const [name, p] of Object.entries(h.by_process)) out[name] = (out[name] ?? 0) + p.credits;
    return Object.entries(out).sort((a, b) => b[1] - a[1]);
  }, [data]);
  const unit = range === "30d" ? "day" : "hour";
  const tickAt = range === "24h" ? [0, 6, 12, 18, 23] : range === "7d" ? [0, 48, 96, 144, 167] : [0, 7, 14, 21, 29];

  return (
    <Panel
      id="h-rpc-history"
      title="History"
      note="Credits counted in each hour's snapshot. Hours without a snapshot (a restart, say) are left blank."
      aside={<Seg value={range} options={RANGES} onChange={setRange} label="History range" />}
    >
      {!load || (state?.range === range && state.error) ? (
        <NotReported>This gateway doesn&apos;t keep hourly history yet.</NotReported>
      ) : !data ? (
        <Skeleton className="h-[200px]" />
      ) : data.hours.length === 0 ? (
        <NotReported>No hourly snapshot has been taken yet; the first comes at the top of the hour.</NotReported>
      ) : (
        <>
          <BarChart
            bars={slots.map((s) => ({ ts: s.ts, value: s.credits }))}
            label={`RPC credits per ${unit}, last ${range === "24h" ? "24 hours" : range === "7d" ? "7 days" : "30 days"}`}
            caption={`Credits per ${unit}`}
            readout={(b) => (b.value == null ? `${range === "30d" ? day(b.ts, zone) : dayClock(b.ts, zone)}: no snapshot` : `${range === "30d" ? day(b.ts, zone) : dayClock(b.ts, zone)}: ${n(b.value)} credits`)}
            ticks={tickAt.filter((i) => i < slots.length).map((i) => ({ at: i, text: range === "24h" ? clock(slots[i].ts, zone) : day(slots[i].ts, zone) }))}
          />
          <p className="mt-4 text-[14px] text-soft">
            {count(total)} credits over {covered} {unit}
            {covered === 1 ? "" : "s"} with snapshots
            {byProcess.length > 0 && (
              <>
                : {byProcess.map(([name, c], i) => (
                  <span key={name}>
                    {i > 0 ? ", " : ""}
                    {processName(name)} <span className="num">{count(c)}</span>
                  </span>
                ))}
              </>
            )}
            .{!data.stored && " Kept in memory only: a restart starts it again."}
          </p>
        </>
      )}
    </Panel>
  );
}

export function RpcSection({ h, loadHistory }: { h: HealthDetail; loadHistory: ((range: Range) => Promise<unknown>) | null }) {
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      <Today h={h} />
      <History load={loadHistory} />
    </div>
  );
}
