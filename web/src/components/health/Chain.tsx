/** Chain and feed: how far the index is behind the chain, the live transaction feed, and this gateway's own start and records. */
import { Stat } from "../bits";
import { ago, HealthDetail, processName } from "../../lib/health";
import { dayClock, n, NotReported, Ok, Panel, Stats, Table, td, tdLast, Since } from "./parts";
import { useTimeZone } from "../../lib/timezone";

const HISTORY: Record<string, string> = {
  mongodb: "replayed the kept transactions from its database",
  chain: "read the whole chain's history",
  skipped: "skipped replaying history",
  failed: "couldn't replay history",
  starting: "is still starting",
};

const mb = (b: number) => `${(b / 1_000_000).toFixed(b >= 10_000_000 ? 0 : 1)} MB`;

function Index({ h }: { h: HealthDetail }) {
  const c = h.chain;
  const behind = c.lag_slots * 0.4;
  return (
    <Panel id="h-index" title="Index" note="The gateway keeps a copy of the chain's markets and trades so pages load fast. The chain stays the source of truth; the copy can always be rebuilt from it.">
      <Stats>
        <Stat label="Chain slot" value={c.slot ? n(c.slot) : "–"} sub={c.chain_ts ? <>chain time <Since now={h.now} ts={c.chain_ts} /></> : undefined} />
        <Stat label="Trade history at" value={c.indexed_slot ? n(c.indexed_slot) : "–"} />
        <Stat label="Behind" value={<span className={c.lag_slots > 300 ? "text-accent" : ""}>{n(c.lag_slots)} slots</span>} sub={`about ${ago(behind)}`} />
      </Stats>
      <div className="mt-5">{c.lag_slots <= 300 ? <Ok>Trade history is keeping up with the chain.</Ok> : <p className="text-[15px] text-soft">Trade history is behind; new trades show up late until it catches up.</p>}</div>
    </Panel>
  );
}

function FeedPanel({ h }: { h: HealthDetail }) {
  const f = h.feed;
  return (
    <Panel id="h-feed" title="Transaction feed" note="New transactions arrive over a live connection. While it's down the gateway polls the chain every 3 s instead (more RPC calls), and a check every minute catches anything the feed missed.">
      {!f ? (
        <NotReported>This gateway doesn&apos;t report its feed yet.</NotReported>
      ) : (
        <>
          <p className="mb-5 flex items-center gap-2.5 text-[17px]">
            {f.live ? <span className="live-dot" aria-hidden /> : <span className="inline-block h-2 w-2 rounded-full bg-no" aria-hidden />}
            {f.live
              ? `Live${f.live_since_ts ? ` for ${ago(h.now - f.live_since_ts)}` : ""}`
              : `Down${f.down_for_secs != null ? ` for ${ago(f.down_for_secs)}` : ""}: polling the chain instead`}
            {f.live && f.last_message_age_secs != null && <span className="text-[14px] text-muted">· last message {ago(f.last_message_age_secs)} ago</span>}
          </p>
          <Stats>
            <Stat label="Reconnects" value={n(f.reconnects)} sub="since start" />
            <Stat label="Drops" value={n(f.drops_last_24h)} sub={`${n(f.drops_last_hour)} in the last hour`} />
            <Stat label="Time spent polling" value={ago(f.polling_secs)} sub="since start" />
            <Stat
              label="Missed by the feed"
              value={<span className={f.missed_last_hour ? "text-accent" : ""}>{n(f.missed_last_24h)}</span>}
              sub={`in 24 h · ${n(f.missed_total)} in all, found by ${n(f.history_checks)} checks`}
            />
          </Stats>
          <div className="mt-5">
            {f.missed_last_hour === 0 && f.live ? (
              <Ok>The feed delivered every transaction in the last hour.</Ok>
            ) : f.missed_last_hour > 0 ? (
              <p className="text-[15px] text-soft">The history check found {n(f.missed_last_hour)} transaction{f.missed_last_hour === 1 ? "" : "s"} in the last hour that the feed missed; they were indexed late, not lost.</p>
            ) : null}
          </div>
        </>
      )}
    </Panel>
  );
}

function Gateway({ h }: { h: HealthDetail }) {
  const { zone } = useTimeZone();
  const d = h.deploy;
  const ev = h.events;
  const logs = h.logs;
  const s = h.snapshots;
  const sum = (m: Record<string, number> | undefined) => Object.values(m ?? {}).reduce((a, b) => a + b, 0);
  return (
    <Panel id="h-gateway" title="This gateway" note="When it started, how it rebuilt its copy of the chain, and what it keeps for this page: hourly snapshots, an event log and its processes' log lines.">
      {!d && !ev && !logs ? (
        <NotReported>This gateway doesn&apos;t report these details yet.</NotReported>
      ) : (
        <div className="grid gap-6 [&>*]:min-w-0">
          <Stats>
            <Stat label="Started" value={d?.started_ts ? dayClock(d.started_ts, zone) : "–"} sub={d?.uptime_secs != null ? `up ${ago(d.uptime_secs)}` : undefined} />
            <Stat
              label="Start-up"
              value={d?.startup_secs != null ? `${d.startup_secs.toFixed(1)} s` : "–"}
              sub={d?.history ? `${HISTORY[d.history] ?? d.history}${d.replayed_transactions ? ` (${n(d.replayed_transactions)})` : ""}` : undefined}
            />
            <Stat label="Hourly snapshots" value={s ? n(s.kept_in_memory) : "–"} sub={s ? (s.stored ? "also kept in the database" : "in memory only") : undefined} />
            <Stat
              label="Events, 24 h"
              value={ev ? n(sum(ev.last_24h)) : "–"}
              sub={ev ? `${n(ev.last_24h.warn ?? 0)} warnings, ${n(ev.last_24h.error ?? 0)} errors` : undefined}
            />
          </Stats>
          {logs && logs.processes.length > 0 && (
            <div>
              <h4 className="label mb-2">Log lines, last hour</h4>
              <Table caption="Log lines by process in the last hour" head={["Process", "Lines", "Warnings", "Errors"]} min={420}>
                {logs.processes.map((p) => (
                  <tr key={p.name} className="border-t border-line">
                    <th scope="row" className="py-2.5 pr-4 text-left font-normal">
                      {processName(p.name)}
                    </th>
                    <td className={td}>{n(p.lines_last_hour)}</td>
                    <td className={`${td} ${p.warn_last_hour ? "" : "text-muted"}`}>{n(p.warn_last_hour)}</td>
                    <td className={`${tdLast} ${p.error_last_hour ? "text-no" : "text-muted"}`}>{n(p.error_last_hour)}</td>
                  </tr>
                ))}
              </Table>
              {logs.daily_cap_bytes > 0 && (
                <p className="mt-3 text-[13px] text-muted">
                  {mb(logs.stored_bytes_today)} of today&apos;s {mb(logs.daily_cap_bytes)} log allowance used{logs.keep_days ? `; lines are kept ${logs.keep_days} days` : ""}.
                </p>
              )}
            </div>
          )}
        </div>
      )}
    </Panel>
  );
}

export function ChainSection({ h }: { h: HealthDetail }) {
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      <Index h={h} />
      <FeedPanel h={h} />
      <Gateway h={h} />
    </div>
  );
}
