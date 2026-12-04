/** Recent events (GET /v1/ops/events, public ones only), filterable by level and kind, and the failed sends browsers reported. */
import { useEffect, useMemo, useState } from "react";
import { Seg } from "../../pages/Markets";
import { Skeleton } from "../bits";
import { actionName, eventKindName, HealthDetail, normalizeEvents, OpsEvent, processName } from "../../lib/health";
import { clock, dayClock, LevelIcon, MarketLink, n, NotReported, Ok, Panel } from "./parts";

export interface EventQuery {
  level: "" | "warn" | "error";
  kind: string;
}

const LEVELS: Array<[EventQuery["level"], string]> = [
  ["", "All"],
  ["warn", "Warnings"],
  ["error", "Errors"],
];

const PHASES: Record<string, string> = { simulate: "checking it first", sign: "signing", send: "sending", confirm: "confirming" };

function BrowserReports({ h }: { h: HealthDetail }) {
  const c = h.client_errors;
  return (
    <Panel id="h-browsers" title="Failed sends in browsers" note="When a send or its check before signing fails in someone's browser, the app reports what failed: the kind of action, the step and the error. Never a wallet address or anything about the person.">
      {!c ? (
        <NotReported>This gateway doesn&apos;t collect browser reports yet.</NotReported>
      ) : c.last_24h === 0 ? (
        <Ok>No browser reported a failed send in the last day.</Ok>
      ) : (
        <div className="grid gap-5 md:grid-cols-2 [&>*]:min-w-0">
          <div>
            <p className="text-[15px]">
              <span className="num">{n(c.last_hour)}</span> in the last hour, <span className="num">{n(c.last_24h)}</span> in the last day.
            </p>
            <ul className="mt-3 grid text-[15px]">
              {c.by_action.map((a) => (
                <li key={`${a.action}:${a.phase}`} className="flex justify-between gap-4 border-t border-line py-2 first:border-t-0">
                  <span className="text-soft">
                    {actionName(a.action)}, while {PHASES[a.phase] ?? a.phase}
                  </span>
                  <span className="num">{n(a.count)}</span>
                </li>
              ))}
            </ul>
          </div>
          <div>
            <h4 className="label mb-2">The program&apos;s errors</h4>
            {c.by_error.length === 0 ? (
              <p className="text-[15px] text-muted">None of them came from the program itself.</p>
            ) : (
              <ul className="grid text-[15px]">
                {c.by_error.map((e) => (
                  <li key={e.error} className="flex justify-between gap-4 border-t border-line py-2 first:border-t-0">
                    <span className="num text-[14px]">{e.error}</span>
                    <span className="num">{n(e.count)}</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}
    </Panel>
  );
}

function EventRow({ e, now }: { e: OpsEvent; now: number }) {
  const today = new Date(e.ts * 1000).toDateString() === new Date(now * 1000).toDateString();
  return (
    <li className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 border-t border-line py-3 first:border-t-0 first:pt-0">
      <LevelIcon level={e.level} />
      <div className="min-w-0">
        <p className="flex flex-wrap items-baseline gap-x-2 text-[13px] text-muted">
          <span className="num">{today ? clock(e.ts) : dayClock(e.ts)}</span>
          <span>{eventKindName(e.kind)}</span>
          {e.source && <span>· {processName(e.source)}</span>}
        </p>
        <p className="mt-0.5 break-words text-[15px] leading-relaxed">
          {e.msg}{" "}
          {e.market && (
            <MarketLink address={e.market}>
              {e.market_title ? <span>{e.market_title}</span> : <span className="whitespace-nowrap">Open the market</span>}
            </MarketLink>
          )}
        </p>
      </div>
    </li>
  );
}

function EventLog({ h, load }: { h: HealthDetail; load: ((q: EventQuery) => Promise<unknown>) | null }) {
  const [q, setQ] = useState<EventQuery>({ level: "", kind: "" });
  const [state, setState] = useState<{ key: string; events: OpsEvent[] | null; error: boolean } | null>(null);
  const key = `${q.level}|${q.kind}`;
  // Reloaded with each refresh of the page's report (h.now); the list on screen stays until the new one arrives.
  useEffect(() => {
    if (!load) return;
    let alive = true;
    const [level, kind] = key.split("|") as [EventQuery["level"], string];
    load({ level, kind }).then(
      (raw) => alive && setState({ key, events: normalizeEvents(raw), error: false }),
      () => alive && setState((s) => (s?.key === key && s.events ? s : { key, events: null, error: true })),
    );
    return () => {
      alive = false;
    };
  }, [load, key, h.now]);

  // Kinds to filter by: those counted in the last day plus any on screen.
  const kinds = useMemo(() => {
    const set = new Set(Object.keys(h.events?.by_kind_24h ?? {}));
    for (const e of state?.events ?? []) set.add(e.kind);
    if (q.kind) set.add(q.kind);
    return [...set].sort();
  }, [h.events, state, q.kind]);

  const events = state?.key === key ? state.events : null;
  const filtered = q.level !== "" || q.kind !== "";
  return (
    <Panel
      id="h-events"
      title="Event log"
      note="What the gateway and the bots recorded in the last day, newest first: settlements, readings, failures, problems opening and closing. Events about a market are public; the rest stay with the operator."
    >
      {!load || (state?.key === key && state.error) ? (
        <NotReported>This gateway doesn&apos;t keep an event log yet.</NotReported>
      ) : (
        <>
          <div className="mb-5 flex flex-wrap items-center gap-3">
            <Seg value={q.level} options={LEVELS} onChange={(level) => setQ((o) => ({ ...o, level }))} label="Level" />
            <label className="sr-only" htmlFor="h-event-kind">
              Kind
            </label>
            <select id="h-event-kind" className="input h-[42px] w-auto min-w-[180px] max-w-full" value={q.kind} onChange={(e) => setQ((o) => ({ ...o, kind: e.target.value }))}>
              <option value="">All kinds</option>
              {kinds.map((k) => (
                <option key={k} value={k}>
                  {eventKindName(k)}
                </option>
              ))}
            </select>
          </div>
          {!events ? (
            <Skeleton className="h-[240px]" />
          ) : events.length === 0 ? (
            <Ok>{filtered ? "No events match these filters in the last day." : "No events in the last day."}</Ok>
          ) : (
            <ul className="grid" aria-label="Events, newest first">
              {events.map((e, i) => (
                <EventRow key={`${e.ts}:${e.kind}:${i}`} e={e} now={h.now} />
              ))}
            </ul>
          )}
        </>
      )}
    </Panel>
  );
}

export function EventsSection({ h, loadEvents }: { h: HealthDetail; loadEvents: ((q: EventQuery) => Promise<unknown>) | null }) {
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      <EventLog h={h} load={loadEvents} />
      <BrowserReports h={h} />
    </div>
  );
}
