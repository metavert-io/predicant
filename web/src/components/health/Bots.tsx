/**
 * Bots: whether each process is finishing its work, then what the keeper, market maker, agent
 * swarm and (when it runs) the price-market seeder did in the last day (docs/OPS.md): sends by
 * action, refusals and skips by reason, failures by cause, and anything stuck.
 */
import type { ReactNode } from "react";
import { Link } from "react-router";
import { actionName, agentsOf, ago, causeName, failuresOf, HealthDetail, lastOkOf, processName, ProcessStatus, reasonName, section, sectionList, short, stuckOf, sumGroup } from "../../lib/health";
import { CountBars, LevelIcon, MarketLink, n, NotReported, Ok, Panel, Table, td, tdLast, Since } from "./parts";

function Processes({ h }: { h: HealthDetail }) {
  return (
    <Panel id="h-processes" title="Processes" note="Each one writes a report every minute. A process that stops reporting, or stops finishing its passes, shows up here first.">
      {!h.reports_configured && <p className="mb-3 text-[14px] text-muted">Only the gateway reports here; the others need PREDICANT_HEALTH_DIR.</p>}
      {h.processes.length === 0 ? (
        <NotReported>No process has reported yet.</NotReported>
      ) : (
        <ul className="grid text-[15px]">
          {h.processes.map((p) => {
            const sinceOk = p.last_ok_ts ? h.now - p.last_ok_ts : null;
            const failing = p.last_error_ts != null && (p.last_ok_ts == null || p.last_error_ts > p.last_ok_ts);
            return (
              <li key={p.name} className="grid gap-1 border-t border-line py-3 first:border-t-0 first:pt-0 sm:grid-cols-[200px_1fr] sm:gap-4">
                <span className="flex items-center gap-2 font-medium">
                  <span className={`inline-block h-2 w-2 rounded-full ${!p.reporting || failing ? "bg-no" : "bg-yes"}`} aria-hidden />
                  {processName(p.name)}
                </span>
                <span className="text-soft">
                  {!p.reporting ? `Stopped reporting ${ago(h.now - p.updated_ts)} ago.` : sinceOk != null ? `Finished a pass ${ago(sinceOk)} ago.` : "No finished pass yet."}{" "}
                  <span className="text-muted">Up {ago(h.now - p.started_ts)}.</span>
                  {p.last_error && p.last_error_ts && (
                    <span className={`mt-1 block break-words text-[14px] ${failing ? "text-no" : "text-muted"}`}>
                      Last error {ago(h.now - p.last_error_ts)} ago: {p.last_error}
                    </span>
                  )}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </Panel>
  );
}

/** Sends and failures by action over the last day, with when each last went through. */
function Activity({ ops, now, what }: { ops: unknown; now: number; what: string }) {
  const sent = sumGroup(ops, "sent");
  const failed = sumGroup(ops, "failed");
  const lastOk = lastOkOf(ops);
  const keys = [...new Set([...Object.keys(sent), ...Object.keys(failed)])].sort((a, b) => (sent[b] ?? 0) - (sent[a] ?? 0) || (failed[b] ?? 0) - (failed[a] ?? 0));
  if (keys.length === 0) return <Ok>No sends in the last day; {what} had nothing to do.</Ok>;
  return (
    <Table caption={`What the ${what} sent in the last 24 hours, by action`} head={["Action", "Sent, 24 h", "Failed, 24 h", "Last went through"]} min={520}>
      {keys.map((k) => (
        <tr key={k} className="border-t border-line">
          <th scope="row" className="py-2.5 pr-4 text-left font-normal">
            {actionName(k)}
          </th>
          <td className={td}>{n(sent[k] ?? 0)}</td>
          <td className={`${td} ${failed[k] ? "text-no" : "text-muted"}`}>{n(failed[k] ?? 0)}</td>
          <td className={`${tdLast} text-soft`}><Since now={now} ts={lastOk[k]} never="–" /></td>
        </tr>
      ))}
    </Table>
  );
}

/** Failures by cause, and what keeps failing the same way. */
function Failures({ ops, now }: { ops: unknown; now: number }) {
  const failures = failuresOf(ops);
  const stuck = stuckOf(ops);
  return (
    <div className="grid gap-5 [&>*]:min-w-0">
      <div>
        <h4 className="label mb-2">Failures by cause, last 24 hours</h4>
        {failures.length === 0 ? (
          <Ok>No failures in the last day.</Ok>
        ) : (
          <ul className="grid">
            {failures.map((f) => (
              <li key={f.cause} className="grid gap-1 border-t border-line py-2.5 first:border-t-0 first:pt-0 sm:grid-cols-[minmax(0,1fr)_auto] sm:gap-4">
                <span className="min-w-0">
                  <span className="text-[15px]">{causeName(f.cause)}</span>
                  {f.action && <span className="text-[14px] text-muted"> · last while trying to {actionName(f.action).toLowerCase()}</span>}
                  {f.example && <span className="mt-0.5 block break-words text-[13px] text-muted">{f.example}</span>}
                </span>
                <span className="num whitespace-nowrap text-[14px] text-soft sm:text-right">
                  {n(f.hour)} last hour · {n(f.day)} in 24 h
                  <span className="block text-[13px] text-muted"><Since now={now} ts={f.last_ts} never="" /></span>
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>
      <div>
        <h4 className="label mb-2">Stuck</h4>
        {stuck.length === 0 ? (
          <Ok>Nothing is failing the same way over and over.</Ok>
        ) : (
          <ul className="grid">
            {stuck.map((s) => (
              <li key={s.key} className="flex gap-3 border-t border-line py-2.5 first:border-t-0 first:pt-0">
                <LevelIcon level="critical" />
                <span className="min-w-0 text-[15px]">
                  {s.action ? actionName(s.action) : s.key === "pass" ? "Its whole pass" : s.key} failed {s.streak} times in a row ({causeName(s.cause)}){s.since ? `, since ${ago(now - s.since)} ago` : ""}.{" "}
                  {s.market && (
                    <MarketLink address={s.market}>
                      <span className="whitespace-nowrap">Open the market</span>
                    </MarketLink>
                  )}
                  {s.example && <span className="mt-0.5 block break-words text-[13px] text-muted">{s.example}</span>}
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

function Keeper({ p, now }: { p: ProcessStatus; now: number }) {
  const ops = p.ops;
  const refused = sumGroup(ops, "refused");
  const timeouts = sumGroup(ops, "timeouts");
  const backoff = section(ops, "backoff");
  const slowest = sectionList(backoff, "slowest");
  const late = sectionList(ops, "late_readings");
  return (
    <Panel id="h-keeper" title="Keeper" note="Clears batches, delivers orders, posts price readings and web evidence, and settles markets. Anyone can run one; this is the deployment's own.">
      <div className="grid gap-6 [&>*]:min-w-0">
        <Activity ops={ops} now={now} what="keeper" />
        <div className="grid gap-6 md:grid-cols-2 [&>*]:min-w-0">
          <div>
            <h4 className="label mb-2">Wouldn&apos;t send, last 24 hours</h4>
            <CountBars label="Why the keeper wouldn't send" rows={Object.entries(refused).map(([k, v]) => [reasonName(k), v])} empty="It sent everything it was asked to." />
          </div>
          <div>
            <h4 className="label mb-2">Ran out of time, last 24 hours</h4>
            <CountBars label="Where the keeper ran out of time" rows={Object.entries(timeouts).map(([k, v]) => [k === "chain" ? "On-chain work" : k === "web" ? "Waiting for witnesses" : reasonName(k), v])} empty="Nothing ran past its deadline." />
          </div>
        </div>
        <div>
          <h4 className="label mb-2">Price readings running late</h4>
          {late.length === 0 ? (
            <Ok>No reading is more than two minutes overdue.</Ok>
          ) : (
            <ul className="grid">
              {late.map((r, i) => (
                <li key={`${String(r.market)}:${String(r.reading)}:${i}`} className="flex gap-3 border-t border-line py-2.5 first:border-t-0 first:pt-0">
                  <LevelIcon level={r.missed === true ? "critical" : "warning"} />
                  <span className="text-[15px]">
                    Reading {["at close", "at close + 30 s", "at close + 60 s"][Number(r.reading)] ?? String(r.reading)}
                    {typeof r.due_ts === "number" ? `, due ${ago(now - r.due_ts)} ago` : ""}
                    {r.missed === true ? ": its window closed, so the market will settle INVALID." : "."}{" "}
                    {typeof r.market === "string" && (
                      <MarketLink address={r.market}>
                        <span className="whitespace-nowrap">Open the market</span>
                      </MarketLink>
                    )}
                    {typeof r.why === "string" && <span className="mt-0.5 block text-[13px] text-muted">Why: {r.why}</span>}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
        <div>
          <h4 className="label mb-2">Web markets waiting longer between tries</h4>
          {slowest.length === 0 ? (
            <Ok>No web market is backing off; witnesses answer in time.</Ok>
          ) : (
            <ul className="grid">
              {slowest.map((s, i) => (
                <li key={`${String(s.market)}:${i}`} className="border-t border-line py-2.5 text-[15px] first:border-t-0 first:pt-0">
                  {typeof s.market === "string" ? <MarketLink address={s.market}>{short(s.market)}</MarketLink> : "A market"}
                  <span className="text-soft">
                    {" "}
                    · its witnesses ran out of time {String(s.strikes ?? "?")} times
                    {typeof s.next_try_ts === "number" ? `; next try ${s.next_try_ts > now ? `in ${ago(s.next_try_ts - now)}` : "now"}` : ""}.
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
        <Failures ops={ops} now={now} />
      </div>
    </Panel>
  );
}

function MarketMaker({ p, now }: { p: ProcessStatus; now: number }) {
  const skipped = sumGroup(p.ops, "skipped");
  return (
    <Panel id="h-mm" title="Market maker" note="Quotes both sides of markets so there is someone to trade with. It passes a market over when the numbers don't work.">
      <div className="grid gap-6 [&>*]:min-w-0">
        <Activity ops={p.ops} now={now} what="market maker" />
        <div>
          <h4 className="label mb-2">Markets passed over, last 24 hours</h4>
          <CountBars label="Why the market maker passed markets over" rows={Object.entries(skipped).map(([k, v]) => [reasonName(k), v])} empty="It quoted every market it looked at." />
        </div>
        <Failures ops={p.ops} now={now} />
      </div>
    </Panel>
  );
}

function Seeder({ p, now }: { p: ProcessStatus; now: number }) {
  const skipped = sumGroup(p.ops, "skipped");
  return (
    <Panel id="h-seeder" title="Price-market seeder" note="Opens SOL and BTC price markets near the live price once an hour, within a daily limit, and withdraws from them once they settle.">
      <div className="grid gap-6 [&>*]:min-w-0">
        <Activity ops={p.ops} now={now} what="seeder" />
        <div>
          <h4 className="label mb-2">Markets left out, last 24 hours</h4>
          <CountBars label="Why the seeder left planned markets out" rows={Object.entries(skipped).map(([k, v]) => [reasonName(k), v])} empty="It made every market it planned." />
        </div>
        <Failures ops={p.ops} now={now} />
      </div>
    </Panel>
  );
}

function Swarm({ p, now }: { p: ProcessStatus; now: number }) {
  const agents = agentsOf(p.ops);
  const rescue = sumGroup(p.ops, "rescue");
  return (
    <Panel id="h-swarm" title="Agent swarm" note="Demo trading agents, each with its own budget. An agent failing the same way three times in a row is stuck.">
      <div className="grid gap-6 [&>*]:min-w-0">
        <Activity ops={p.ops} now={now} what="swarm" />
        <div>
          <h4 className="label mb-2">Agents</h4>
          {agents.length === 0 ? (
            <Ok>No agent has traded or failed since the swarm started.</Ok>
          ) : (
            <Table caption="Each agent's last trade, last failure and failure streak" head={["Agent", "Last trade", "Last failure", "Streak"]} min={600} left={[0, 2]}>
              {agents.map((a) => (
                <tr key={a.name} className="border-t border-line">
                  <th scope="row" className="py-2.5 pr-4 text-left align-top font-normal">
                    <span className="flex items-center gap-2">
                      <span className={`inline-block h-2 w-2 shrink-0 rounded-full ${a.stuck ? "bg-no" : a.streak > 0 ? "bg-accent" : "bg-yes"}`} aria-hidden />
                      <span className="num text-[14px]">{a.name}</span>
                    </span>
                    {a.stuck && <span className="mt-0.5 block text-[13px] text-no">Stuck{a.since ? ` for ${ago(now - a.since)}` : ""}</span>}
                  </th>
                  <td className={`${td} text-soft`}><Since now={now} ts={a.last_trade_ts} /></td>
                  <td className="py-2.5 pr-4 text-left align-top text-[14px]">
                    {a.last_failure ? (
                      <>
                        <span className="text-soft">{causeName(a.last_failure.cause)}</span>
                        <span className="text-muted"> · <Since now={now} ts={a.last_failure.ts} never="" /></span>
                        {a.last_failure.msg && <span className="block break-words text-[13px] text-muted">{a.last_failure.msg}</span>}
                      </>
                    ) : (
                      <span className="text-muted">None</span>
                    )}
                  </td>
                  <td className={`${tdLast} ${a.stuck ? "text-no" : ""}`}>{a.streak}</td>
                </tr>
              ))}
            </Table>
          )}
        </div>
        {(rescue.helped ?? 0) + (rescue.left_alone ?? 0) > 0 && (
          <p className="text-[14px] text-muted">
            Quiet markets in the last day: a scout traded {n(rescue.helped ?? 0)}, and {n(rescue.left_alone ?? 0)} were left alone.
          </p>
        )}
        <Failures ops={p.ops} now={now} />
      </div>
    </Panel>
  );
}

const BOTS: Array<[name: string, title: string, render: (p: ProcessStatus, now: number) => ReactNode]> = [
  ["keeper", "Keeper", (p, now) => <Keeper p={p} now={now} />],
  ["market-maker", "Market maker", (p, now) => <MarketMaker p={p} now={now} />],
  ["swarm", "Agent swarm", (p, now) => <Swarm p={p} now={now} />],
];

export function BotsSection({ h }: { h: HealthDetail }) {
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      <Processes h={h} />
      {BOTS.map(([name, title, render]) => {
        const p = h.processes.find((x) => x.name === name);
        if (p?.ops) return <div key={name}>{render(p, h.now)}</div>;
        return (
          <Panel key={name} id={`h-${name}`} title={title}>
            <NotReported>
              {p ? `The ${title.toLowerCase()} runs but doesn't report its activity yet (an older version).` : `No ${title.toLowerCase()} reports to this gateway.`}
            </NotReported>
          </Panel>
        );
      })}
      {/* Optional: shown only when one reports. */}
      {(() => {
        const p = h.processes.find((x) => x.name === "seeder");
        return p?.ops ? <Seeder p={p} now={h.now} /> : null;
      })()}
      <p className="text-[13px] text-muted">
        Witnesses have their own section. Bots run off the chain: if one stops, <Link className="link" to="/build">anyone can run a keeper</Link>.
      </p>
    </div>
  );
}
