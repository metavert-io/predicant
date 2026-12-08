/**
 * The Portfolio's positions, in two tabs: Open (what to redeem first, then what
 * settles next) and Past (finished markets, newest settlement first). The
 * grouping and order come from lib/positiongroups; the page owns the actions.
 */
import { KeyboardEvent, ReactNode, useEffect, useState } from "react";
import { Timer } from "@phosphor-icons/react";
import { countdown } from "../lib/onboarding";
import { Link } from "react-router";
import { marketTradingEnd } from "../lib/constants";
import { cents, shares, signedUsd, usd } from "../lib/format";
import { UTC } from "../lib/time";
import { timesFor, useTimes } from "../lib/timezone";
import { Sort, SortDir, sortRows } from "../lib/history";
import type { OpenRow, PastKind, PastRow, PositionGroups } from "../lib/positiongroups";
import type { PnlView } from "../lib/types";
import { pnlColor, SortTh } from "./PortfolioHistory";

export type PositionsTab = "open" | "past";
export type PosKey = "market" | "yes" | "no" | "worth" | "pnl" | "settles";

/** The phone sort menu's choices; the default ("settles-asc") is the grouped order. */
export const POS_SORTS: Array<[string, string, PosKey, SortDir]> = [
  ["settles-asc", "Settles soonest", "settles", "asc"],
  ["settles-desc", "Settles latest", "settles", "desc"],
  ["worth-desc", "Worth the most", "worth", "desc"],
  ["pnl-desc", "Biggest gain", "pnl", "desc"],
  ["pnl-asc", "Biggest loss", "pnl", "asc"],
  ["market-asc", "Market, A to Z", "market", "asc"],
];
export const DEFAULT_POS_SORT: Sort<PosKey> = { key: "settles", dir: "asc" };
const POS_KEYS: PosKey[] = ["market", "yes", "no", "worth", "pnl", "settles"];

/** "worth-desc" from the URL; anything else is the default. */
export function parsePosSort(s: string | null): Sort<PosKey> {
  const [k, d] = (s ?? "").split("-");
  return POS_KEYS.includes(k as PosKey) && (d === "asc" || d === "desc") ? { key: k as PosKey, dir: d } : DEFAULT_POS_SORT;
}
export const posSortParam = (s: Sort<PosKey>): string | null => (s.key === DEFAULT_POS_SORT.key && s.dir === DEFAULT_POS_SORT.dir ? null : `${s.key}-${s.dir}`);

/** Worth now: what a settled position pays, else its shares at today's price. */
export function worthOf(r: OpenRow): number {
  const p = r.position;
  if (p.status === "settled") return p.redeemable;
  return r.market ? p.yes * r.market.price_yes + p.no * (1 - r.market.price_yes) : 0;
}

/** A group in the chosen order: the grouped order itself for "Settles", else by the column (ties keep the grouped order). */
export function orderGroup(rows: OpenRow[], sort: Sort<PosKey>, pnlOf: (market: string) => number | null): OpenRow[] {
  if (sort.key === "settles") return sort.dir === "asc" ? rows : [...rows].reverse();
  return sortRows(
    rows,
    (r) => {
      switch (sort.key) {
        case "market":
          return r.title;
        case "yes":
          return r.position.yes;
        case "no":
          return r.position.no;
        case "worth":
          return worthOf(r);
        case "pnl":
          return pnlOf(r.position.market);
      }
    },
    sort.dir,
  );
}

const outcomeWord = (o: string | null | undefined) => (o === "invalid" ? "INVALID" : (o ?? "").toUpperCase());

/** When an open row settles, in words (in the viewer's zone, with its label, as every time in the app). */
export function settlesText(r: OpenRow, now: number, zone: string = UTC): { main: string; sub?: string } {
  const times = timesFor(zone);
  const p = r.position;
  const m = r.market;
  if (r.group === "redeem") return { main: `Settled ${outcomeWord(p.outcome)}`, sub: r.at !== null ? times.dateTime(r.at) : undefined };
  if (!m || r.at === null) return { main: "–" };
  if (r.group === "trading") return { main: times.dateTime(r.at) };
  if (m.status !== "trading") return { main: "Result posted, settling soon" };
  if (r.at > now) return { main: `Trading over, result due ${times.dateTime(r.at)}` };
  return { main: `Closed ${times.dateTime(m.close_ts)}, awaiting result` };
}

/** Less than an hour to go: a countdown to `at` (unix seconds), ticking every second. */
export function ClosingSoon({ at }: { at: number }) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  const left = at - now;
  const soon = left > 0 && left < 3600;
  useEffect(() => {
    if (at - Date.now() / 1000 <= 0) return;
    // Every second inside the last hour; until then, a look every half minute.
    const t = setInterval(() => setNow(Date.now() / 1000), soon ? 1000 : 30_000);
    return () => clearInterval(t);
  }, [at, soon]);
  if (!soon) return null;
  return (
    <span className="num mt-0.5 flex items-center gap-1.5 text-[14px] font-medium" style={{ color: "var(--p-accent)" }} data-testid="closing-soon" role="timer">
      <Timer size={15} aria-hidden /> {countdown(left)} left
    </span>
  );
}

const PAST_PAGE = 20;

export function PositionsSection(props: {
  groups: PositionGroups;
  tab: PositionsTab;
  onTab: (t: PositionsTab) => void;
  sort: Sort<PosKey>;
  onSort: (s: Sort<PosKey>) => void;
  pnl: PnlView | null | undefined;
  fresh: ReadonlySet<string>;
  /** False without a gateway: Past then lists only losing shares still in the wallet. */
  hasHistory: boolean;
  /** The "Redeem all" button, shown with the Open tab. */
  redeemAll?: ReactNode;
  /** The action cell of an open row (Redeem, Trade, See market). */
  action: (r: OpenRow) => ReactNode;
}) {
  const { groups, tab, onTab, sort, onSort, pnl, fresh, hasHistory, redeemAll, action } = props;
  const openCount = groups.redeem.length + groups.open.length;
  const tabs: Array<[PositionsTab, string, number]> = [
    ["open", "Open", openCount],
    ["past", "Past", groups.past.length],
  ];
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft" && e.key !== "Home" && e.key !== "End") return;
    e.preventDefault();
    const next: PositionsTab = e.key === "Home" ? "open" : e.key === "End" ? "past" : tab === "open" ? "past" : "open";
    onTab(next);
    document.getElementById(`pos-tab-${next}`)?.focus();
  };

  return (
    <section className="mt-10" aria-labelledby="positions">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <h2 id="positions" className="text-[28px]">
          Positions
        </h2>
        {tab === "open" && redeemAll}
      </div>
      {tab === "open" && openCount > 0 && (
        <label className="mt-4 flex items-center gap-2 sm:hidden">
          <span className="shrink-0 text-[14px] font-medium text-soft">Sort by</span>
          <select
            className="input h-11 flex-1"
            value={POS_SORTS.find(([, , k, d]) => k === sort.key && d === sort.dir)?.[0] ?? ""}
            onChange={(e) => {
              const o = POS_SORTS.find(([v]) => v === e.target.value);
              if (o) onSort({ key: o[2], dir: o[3] });
            }}
          >
            {!POS_SORTS.some(([, , k, d]) => k === sort.key && d === sort.dir) && <option value="">Custom</option>}
            {POS_SORTS.map(([v, l]) => (
              <option key={v} value={v}>
                {l}
              </option>
            ))}
          </select>
        </label>
      )}
      <div className="card mt-4">
        <div className="tabs" role="tablist" aria-label="Positions" onKeyDown={onKey}>
          {tabs.map(([id, label, n]) => (
            <button
              key={id}
              id={`pos-tab-${id}`}
              type="button"
              role="tab"
              aria-selected={tab === id}
              aria-controls="pos-panel"
              tabIndex={tab === id ? 0 : -1}
              onClick={() => onTab(id)}
            >
              {label}
              <span className="num ml-2 text-[13px] text-muted">{n}</span>
            </button>
          ))}
        </div>
        <div id="pos-panel" role="tabpanel" aria-labelledby={`pos-tab-${tab}`}>
          {tab === "open" ? (
            <OpenTable groups={groups} sort={sort} onSort={onSort} pnl={pnl} fresh={fresh} action={action} />
          ) : (
            <PastTable rows={groups.past} fresh={fresh} hasHistory={hasHistory} />
          )}
        </div>
      </div>
    </section>
  );
}

function EmptyNote({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="p-6">
      <p className="text-[17px]">{title}</p>
      {children}
    </div>
  );
}

function OpenTable({ groups, sort, onSort, pnl, fresh, action }: { groups: PositionGroups; sort: Sort<PosKey>; onSort: (s: Sort<PosKey>) => void; pnl: PnlView | null | undefined; fresh: ReadonlySet<string>; action: (r: OpenRow) => ReactNode }) {
  const times = useTimes();
  if (groups.redeem.length + groups.open.length === 0)
    return (
      <EmptyNote title="No open positions.">
        <p className="mt-1 text-soft">Pick a market and buy YES or NO; your shares land here when the batch clears.</p>
        <Link to="/" className="btn btn--secondary mt-4">
          See open markets
        </Link>
      </EmptyNote>
    );
  const pnlBy = new Map((pnl?.markets ?? []).map((r) => [r.market, r]));
  const pnlOf = (k: string) => pnlBy.get(k)?.pnl ?? null;
  const now = Date.now() / 1000;
  const cols = pnl ? 7 : 6;
  const group = (id: string, label: string, rows: OpenRow[], empty: string) => (
    <tbody aria-labelledby={id}>
      <tr className="border-t border-line">
        <th id={id} scope="rowgroup" colSpan={cols} className="px-5 pb-2 pt-5 text-left text-[13px] font-medium text-soft">
          {label}
          <span className="num ml-2 text-muted">{rows.length}</span>
        </th>
      </tr>
      {rows.length === 0 ? (
        <tr>
          <td colSpan={cols} className="px-5 pb-5 text-[15px] text-muted">
            {empty}
          </td>
        </tr>
      ) : (
        orderGroup(rows, sort, pnlOf).map((r) => {
          const p = r.position;
          const m = r.market;
          const s = settlesText(r, now, times.zone);
          return (
            <tr key={p.market} className="border-t border-line" data-group={r.group}>
              <td className="max-w-[420px] px-5 py-3.5">
                <Link className="link" to={`/m/${p.market}`}>
                  {r.title}
                </Link>
                {fresh.has(p.market) && <span className="new-pill" data-testid="new-result">New</span>}
                <p className="mt-0.5 text-[13px] text-muted">{p.status === "settled" ? `Settled ${outcomeWord(p.outcome)}` : m ? `YES at ${cents(m.price_yes)}` : ""}</p>
              </td>
              <td className="num px-3 py-3.5" style={{ color: p.yes ? "var(--yes)" : "var(--p-muted)" }}>
                {shares(p.yes)}
              </td>
              <td className="num px-3 py-3.5" style={{ color: p.no ? "var(--no)" : "var(--p-muted)" }}>
                {shares(p.no)}
              </td>
              <td className="num px-3 py-3.5">{usd(worthOf(r))}</td>
              {pnl && (
                <td className="num px-3 py-3.5" style={{ color: pnlColor(pnlOf(p.market) ?? 0) }}>
                  {pnlBy.has(p.market) ? signedUsd(pnlBy.get(p.market)!.pnl) : "–"}
                </td>
              )}
              <td className="px-3 py-3.5 text-[14px] text-soft">
                {s.main}
                {r.at !== null && <ClosingSoon at={r.at} />}
                {s.sub && <span className="block text-[13px] text-muted">{s.sub}</span>}
              </td>
              <td className="px-5 py-3.5 text-right">{action(r)}</td>
            </tr>
          );
        })
      )}
    </tbody>
  );
  return (
    <div className="relative overflow-x-auto">
      <table className="w-full min-w-[640px] text-left text-[15px]">
        <thead>
          <tr className="text-[13px] text-muted">
            <SortTh k="market" sort={sort} onSort={onSort} natural="asc" className="px-5">
              Market
            </SortTh>
            <SortTh k="yes" sort={sort} onSort={onSort} className="px-3">
              YES
            </SortTh>
            <SortTh k="no" sort={sort} onSort={onSort} className="px-3">
              NO
            </SortTh>
            <SortTh k="worth" sort={sort} onSort={onSort} className="px-3">
              Now worth
            </SortTh>
            {pnl && (
              <SortTh k="pnl" sort={sort} onSort={onSort} className="px-3">
                Gain or loss
              </SortTh>
            )}
            <SortTh k="settles" sort={sort} onSort={onSort} natural="asc" className="px-3">
              Settles
            </SortTh>
            <th className="px-5 py-3 text-right font-medium">
              <span className="sr-only">Action</span>
            </th>
          </tr>
        </thead>
        {group("pos-g-redeem", "To redeem", groups.redeem, "Nothing to redeem.")}
        {group("pos-g-open", "Settling next", groups.open, "No open positions.")}
      </table>
    </div>
  );
}

const KIND: Record<PastKind, { label: string; color: string }> = {
  redeemed: { label: "Redeemed", color: "var(--yes)" },
  lost: { label: "Lost", color: "var(--no)" },
  sold: { label: "Sold before the result", color: "var(--soft)" },
};

const money = (n: number | null) => (n === null ? "–" : usd(n));

function PastTable({ rows, fresh, hasHistory }: { rows: PastRow[]; fresh: ReadonlySet<string>; hasHistory: boolean }) {
  const times = useTimes();
  const [all, setAll] = useState(false);
  const note = !hasHistory && <p className="mt-1 text-soft">Redeemed markets and money figures come from the gateway's records, and this app is reading Solana directly right now.</p>;
  if (rows.length === 0)
    return (
      <EmptyNote title="No past positions yet.">
        {note ?? <p className="mt-1 text-soft">Markets you were in show here once they settle and you've redeemed, or if your side lost.</p>}
      </EmptyNote>
    );
  const shown = all ? rows : rows.slice(0, PAST_PAGE);
  return (
    <>
      {note && <div className="px-5 pt-4 text-[14px]">{note}</div>}
      <div className="relative overflow-x-auto">
        <table className="w-full min-w-[720px] text-left text-[15px]">
          <thead>
            <tr className="text-[13px] text-muted">
              <th className="px-5 py-3 font-medium">Market</th>
              <th className="px-3 py-3 font-medium">Outcome</th>
              <th className="px-3 py-3 font-medium">You</th>
              <th className="px-3 py-3 text-right font-medium">Put in</th>
              <th className="px-3 py-3 text-right font-medium">Got back</th>
              <th className="px-3 py-3 text-right font-medium">Gain or loss</th>
              <th className="px-5 py-3 font-medium">Settled</th>
            </tr>
          </thead>
          <tbody>
            {shown.map((r) => {
              const k = KIND[r.kind];
              const left = r.held.yes + r.held.no > 0;
              return (
                <tr key={r.market} className="border-t border-line" data-kind={r.kind}>
                  <td className="max-w-[380px] px-5 py-3.5">
                    <Link className="link" to={`/m/${r.market}`}>
                      {r.title}
                    </Link>
                    {fresh.has(r.market) && <span className="new-pill" data-testid="new-result">New</span>}
                    {left && (
                      <p className="mt-0.5 text-[13px] text-muted">
                        {[r.held.yes ? `${shares(r.held.yes)} YES` : "", r.held.no ? `${shares(r.held.no)} NO` : ""].filter(Boolean).join(" and ")} still in your wallet, worth nothing
                      </p>
                    )}
                  </td>
                  <td className="px-3 py-3.5 text-[14px]" style={{ color: r.outcome === "yes" ? "var(--yes)" : r.outcome === "no" ? "var(--no)" : "var(--p-accent)" }}>
                    {r.outcome ? outcomeWord(r.outcome) : "–"}
                  </td>
                  <td className="px-3 py-3.5 text-[14px]" style={{ color: k.color }}>
                    {k.label}
                  </td>
                  <td className="num px-3 py-3.5 text-right">{money(r.cost)}</td>
                  <td className="num px-3 py-3.5 text-right">{money(r.received)}</td>
                  <td className="num px-3 py-3.5 text-right" style={{ color: r.pnl === null ? undefined : pnlColor(r.pnl) }}>
                    {r.pnl === null ? "–" : signedUsd(r.pnl)}
                  </td>
                  <td className="whitespace-nowrap px-5 py-3.5 text-[14px] text-soft">{r.settled_ts ? times.dateTime(r.settled_ts) : r.close_ts ? `Closed ${times.dateTime(r.close_ts)}` : "–"}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {rows.length > PAST_PAGE && !all && (
        <div className="border-t border-line px-5 py-3">
          <button type="button" className="btn btn--secondary btn--sm" onClick={() => setAll(true)}>
            Show all {rows.length}
          </button>
        </div>
      )}
    </>
  );
}

/** The action cell for an open row that can't be redeemed: trade while trading, else the market. */
export function marketLink(r: OpenRow): ReactNode {
  const m = r.market;
  return (
    <Link className="btn btn--secondary btn--sm" to={`/m/${r.position.market}`}>
      {m && m.status === "trading" && marketTradingEnd(m) > Date.now() / 1000 ? "Trade" : "See market"}
    </Link>
  );
}
