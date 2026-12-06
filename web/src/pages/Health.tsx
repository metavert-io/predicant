/**
 * Health: how the hosted deployment is running. A summary first (is everything fine, what needs
 * attention, the commit and uptime, the RPC budget), then sections behind tabs: markets and
 * settlement, bots, witnesses and sources, chain and feed, RPC budget, wallets, the faucet, recent
 * events. Everything comes from the gateway (GET /v1/health/detail, /v1/health/history,
 * /v1/faucet/log, /v1/ops/events);
 * an older gateway leaves sections out, and those say so instead of breaking the page.
 */
import { CheckCircle, Heartbeat, Info, Warning, WarningOctagon } from "@phosphor-icons/react";
import { KeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router";
import { ErrorNote, Skeleton, Stat } from "../components/bits";
import { BotsSection } from "../components/health/Bots";
import { ChainSection } from "../components/health/Chain";
import { EventQuery, EventsSection } from "../components/health/Events";
import { FaucetSection } from "../components/health/Faucet";
import { MarketsSection } from "../components/health/Markets";
import { clock, dayClock, MarketLink } from "../components/health/parts";
import { PlanMeter, planShare, Range, RpcSection } from "../components/health/Rpc";
import { WalletsSection } from "../components/health/Wallets";
import { WitnessesSection } from "../components/health/Witnesses";
import { config } from "../lib/config";
import { useData } from "../lib/data";
import { OursFilter } from "../lib/faucetlog";
import { ago, count, HealthDetail, Issue, normalize, sortIssues, Tab, tabOf } from "../lib/health";
import { mockSource } from "../lib/mock";
import { pollVisible } from "../lib/visible";
import { useTimeZone } from "../lib/timezone";

const TABS: Array<{ id: Tab; label: string; title: string }> = [
  { id: "markets", label: "Markets", title: "Markets and settlement" },
  { id: "bots", label: "Bots", title: "Bots" },
  { id: "witnesses", label: "Witnesses", title: "Witnesses and sources" },
  { id: "chain", label: "Chain and feed", title: "Chain and feed" },
  { id: "rpc", label: "RPC budget", title: "RPC budget" },
  { id: "wallets", label: "Wallets", title: "Wallets" },
  { id: "faucet", label: "Faucet", title: "Faucet" },
  { id: "events", label: "Events", title: "Recent events" },
];
const isTab = (v: string | null): v is Tab => TABS.some((t) => t.id === v);

interface HealthApi {
  detail(): Promise<unknown>;
  history(range: Range): Promise<unknown>;
  events(q: EventQuery): Promise<unknown>;
  faucetLog(ours: OursFilter): Promise<unknown>;
}

/** JSON from the gateway; an older gateway answers a route it lacks with the app's HTML, which counts as missing. */
async function getJson(path: string): Promise<unknown> {
  const r = await fetch(`${config.gatewayUrl}${path}`);
  if (!r.ok) throw new Error(`The gateway answered ${r.status}.`);
  if (!(r.headers.get("content-type") ?? "").includes("json")) throw new Error("The gateway doesn't answer this yet.");
  return r.json();
}

/** Where the page's numbers come from: the demo's fixtures, the gateway, or nowhere. */
function healthApi(): HealthApi | null {
  if (config.mock) {
    const m = mockSource().health();
    return { detail: async () => m.detail(), history: async (r) => m.history(r), events: async (q) => m.events(q), faucetLog: async (o) => m.faucetLog(o) };
  }
  if (!config.gatewayUrl) return null;
  return {
    detail: () => getJson("/v1/health/detail"),
    history: (r) => getJson(`/v1/health/history?range=${r}`),
    events: (q) => {
      const p = new URLSearchParams({ limit: "100" });
      if (q.level) p.set("level", q.level);
      if (q.kind) p.set("kind", q.kind);
      return getJson(`/v1/ops/events?${p}`);
    },
    faucetLog: (ours) => getJson(`/v1/faucet/log?limit=200${ours ? `&ours=${ours}` : ""}`),
  };
}

const LEVEL_LOOK = {
  critical: { Icon: WarningOctagon, weight: "fill", tone: "text-no", label: "Critical" },
  warning: { Icon: Warning, weight: "fill", tone: "text-accent", label: "Warning" },
  info: { Icon: Info, weight: "regular", tone: "text-muted", label: "Note" },
} as const;

function IssueRow({ issue, onShow }: { issue: Issue; onShow: (t: Tab) => void }) {
  const look = LEVEL_LOOK[issue.level];
  const tab = TABS.find((t) => t.id === tabOf(issue))!;
  return (
    <li className="flex gap-3 border-t border-line py-3 first:border-t-0 first:pt-0">
      <look.Icon size={20} weight={look.weight} className={`mt-0.5 shrink-0 ${look.tone}`} aria-hidden />
      <p className="min-w-0 break-words text-[15px] leading-relaxed">
        <span className={`mr-2 text-[13px] font-medium uppercase tracking-wide ${look.tone}`}>{look.label}</span>
        {issue.text}{" "}
        <span className="whitespace-nowrap text-[14px]">
          {issue.market && (
            <>
              <MarketLink address={issue.market}>Open the market</MarketLink>
              <span className="text-muted"> · </span>
            </>
          )}
          <button type="button" className="link cursor-pointer border-0 p-0 text-[14px] text-soft" onClick={() => onShow(tab.id)}>
            See {tab.label}
          </button>
        </span>
      </p>
    </li>
  );
}

function Summary({ h, onShow }: { h: HealthDetail; onShow: (t: Tab) => void }) {
  const { zone } = useTimeZone();
  const issues = sortIssues(h.issues);
  const critical = issues.filter((i) => i.level === "critical").length;
  const warnings = issues.filter((i) => i.level === "warning").length;
  const notes = issues.length - critical - warnings;
  const plural = (k: number, w: string) => `${k} ${w}${k === 1 ? "" : "s"}`;
  const [title, sub] =
    critical > 0
      ? ["Something is failing", `${plural(critical, "critical issue")}${warnings ? ` and ${plural(warnings, "warning")}` : ""}, the most severe first.`]
      : warnings > 0
        ? ["Running, with warnings", `${plural(warnings, "warning")}: nothing is failing, but ${warnings === 1 ? "this needs" : "these need"} a look.`]
        : ["Everything is running", notes > 0 ? `Nothing needs attention; ${plural(notes, "note")} below.` : "Nothing needs attention."];
  const d = h.deploy;
  const gateway = h.processes.find((p) => p.name === "gateway");
  const uptime = d?.uptime_secs ?? (gateway ? h.now - gateway.started_ts : null);
  const commit = d?.commit ?? null;
  const share = planShare(h);
  const plan = h.rpc.plan;
  return (
    <section className="card mt-10 p-5 sm:p-6" aria-labelledby="h-summary">
      <div className="flex items-start gap-3">
        {critical > 0 ? (
          <WarningOctagon size={28} weight="fill" className="mt-1 shrink-0 text-no" aria-hidden />
        ) : warnings > 0 ? (
          <Warning size={28} weight="fill" className="mt-1 shrink-0 text-accent" aria-hidden />
        ) : (
          <CheckCircle size={28} weight="fill" className="mt-1 shrink-0 text-yes" aria-hidden />
        )}
        <div>
          <h2 id="h-summary" className="text-[28px] sm:text-[32px]">
            {title}
          </h2>
          <p className="mt-1 text-soft">{sub}</p>
        </div>
      </div>
      {issues.length > 0 && (
        <ul className="mt-5" aria-label="What needs attention">
          {issues.map((i, n) => (
            <IssueRow key={i.id ?? `${i.area}:${i.text}:${n}`} issue={i} onShow={onShow} />
          ))}
        </ul>
      )}
      <div className="hair mt-6 grid grid-cols-2 gap-5 pt-5 lg:grid-cols-4">
        <Stat
          label="Running commit"
          value={
            commit ? (
              /^[0-9a-f]{7,40}$/i.test(commit) ? (
                <a className="link" href={`https://github.com/metavert-io/predicant/commit/${commit}`} target="_blank" rel="noreferrer">
                  {commit.slice(0, 7)}
                </a>
              ) : (
                commit.slice(0, 12)
              )
            ) : (
              "–"
            )
          }
          sub={d?.version ? `gateway ${d.version}` : commit ? undefined : "not reported by this gateway"}
        />
        <Stat label="Up for" value={uptime != null ? ago(uptime) : "–"} sub={d?.started_ts ? `since ${dayClock(d.started_ts, zone)}` : undefined} />
        <Stat
          label="RPC budget"
          value={share != null ? <span className={share > 1 ? "text-no" : share > 0.7 ? "text-accent" : ""}>{Math.round(share * 100)}%</span> : count(h.rpc.projected_month_credits)}
          sub={
            <>
              {plan ? `of ${plan.name ?? "the plan"} a month at this rate` : "credits a month at this rate; no plan set"}
              {share != null && (
                <span className="mt-2 block">
                  <PlanMeter share={share} />
                </span>
              )}
            </>
          }
        />
        <Stat label="Checked" value={clock(h.now, zone)} sub="refreshes every 30 seconds" />
      </div>
    </section>
  );
}

function Tabs({ tab, onPick, h }: { tab: Tab; onPick: (t: Tab, focus?: boolean) => void; h: HealthDetail }) {
  const byTab = useMemo(() => {
    const m = new Map<Tab, { n: number; critical: boolean }>();
    for (const i of h.issues) {
      // Notes don't call for a look: no badge.
      if (i.level === "info") continue;
      const t = tabOf(i);
      const o = m.get(t) ?? { n: 0, critical: false };
      m.set(t, { n: o.n + 1, critical: o.critical || i.level === "critical" });
    }
    return m;
  }, [h.issues]);
  const onKey = (e: KeyboardEvent) => {
    const at = TABS.findIndex((t) => t.id === tab);
    const go = (i: number) => {
      e.preventDefault();
      onPick(TABS[(i + TABS.length) % TABS.length].id, true);
    };
    if (e.key === "ArrowRight") go(at + 1);
    else if (e.key === "ArrowLeft") go(at - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(TABS.length - 1);
  };
  return (
    <div className="tabs mt-12 overflow-x-auto overflow-y-hidden px-0 [scrollbar-width:none]" role="tablist" aria-label="Health sections" onKeyDown={onKey}>
      {TABS.map((t) => {
        const b = byTab.get(t.id);
        return (
          <button
            key={t.id}
            id={`h-tab-${t.id}`}
            type="button"
            role="tab"
            aria-selected={tab === t.id}
            aria-controls="h-panel"
            tabIndex={tab === t.id ? 0 : -1}
            className="shrink-0 whitespace-nowrap"
            onClick={() => onPick(t.id)}
          >
            {t.label}
            {b && (
              <span className="nav-badge" style={{ background: b.critical ? "var(--no)" : "var(--p-accent)", color: "var(--p-bg)" }}>
                {b.n}
                <span className="sr-only"> {b.n === 1 ? "issue" : "issues"}</span>
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}

export function HealthPage() {
  const { zone } = useTimeZone();
  const { gateway } = useData();
  const api = useMemo(healthApi, []);
  const [h, setH] = useState<HealthDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [params, setParams] = useSearchParams();
  const tab: Tab = isTab(params.get("tab")) ? (params.get("tab") as Tab) : "markets";
  const tabsRef = useRef<HTMLDivElement>(null);

  const load = useCallback(async () => {
    if (!api) return;
    try {
      setH(normalize(await api.detail()));
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [api]);
  useEffect(() => {
    void load();
    const stopPoll = pollVisible(load, 30_000);
    return () => stopPoll();
  }, [load]);

  const pick = useCallback(
    (t: Tab, focus = false) => {
      setParams(
        (p) => {
          const next = new URLSearchParams(p);
          if (t === "markets") next.delete("tab");
          else next.set("tab", t);
          return next;
        },
        { replace: true },
      );
      const btn = document.getElementById(`h-tab-${t}`);
      if (focus) btn?.focus();
      btn?.scrollIntoView({ block: "nearest", inline: "nearest" });
    },
    [setParams],
  );
  const show = useCallback(
    (t: Tab) => {
      pick(t);
      tabsRef.current?.scrollIntoView({ block: "start" });
    },
    [pick],
  );
  const loadHistory = useMemo(() => (api ? (r: Range) => api.history(r) : null), [api]);
  const loadEvents = useMemo(() => (api ? (q: EventQuery) => api.events(q) : null), [api]);
  const loadFaucet = useMemo(() => (api ? (o: OursFilter) => api.faucetLog(o) : null), [api]);
  const current = TABS.find((t) => t.id === tab)!;

  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[820px]">
        <p className="label flex items-center gap-2">
          <Heartbeat size={16} aria-hidden /> Health
        </p>
        <h1 className="mt-3 text-[40px] leading-[1.05] sm:text-[56px]">How this deployment is running</h1>
        <p className="mt-4 text-[18px] leading-relaxed text-soft">
          Whether markets get their readings and settle on time, whether the bots and witnesses are finishing their work, the RPC budget and the operators&apos; SOL. Settlement itself never depends on
          this server: anyone can run a keeper.
        </p>
      </header>

      {!api || (!config.mock && gateway === "none") ? (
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
          <Summary h={h} onShow={show} />
          <div ref={tabsRef} className="scroll-mt-[88px]">
            <Tabs tab={tab} onPick={pick} h={h} />
          </div>
          <div id="h-panel" role="tabpanel" aria-labelledby={`h-tab-${tab}`} className="mt-6 outline-none">
            <h2 className="sr-only">{current.title}</h2>
            {tab === "markets" && <MarketsSection h={h} />}
            {tab === "bots" && <BotsSection h={h} />}
            {tab === "witnesses" && <WitnessesSection h={h} />}
            {tab === "chain" && <ChainSection h={h} />}
            {tab === "rpc" && <RpcSection h={h} loadHistory={loadHistory} />}
            {tab === "wallets" && <WalletsSection h={h} />}
            {tab === "faucet" && <FaucetSection h={h} loadLog={loadFaucet} />}
            {tab === "events" && <EventsSection h={h} loadEvents={loadEvents} />}
          </div>
          <p className="mt-6 text-[13px] text-muted">
            Checked at {clock(h.now, zone)}. Refreshes every 30 seconds.{error ? ` The last refresh failed: ${error}` : ""}
          </p>
        </>
      )}
    </div>
  );
}
