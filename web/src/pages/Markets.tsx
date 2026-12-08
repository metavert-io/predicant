import { config } from "../lib/config";
import { BookOpenText, Heartbeat, MagnifyingGlass, Medal, Play, Plus, Robot, Storefront, UsersThree, Wallet, Wrench, X } from "@phosphor-icons/react";
import { ReactNode, useEffect, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { TagChips, tagHref } from "../components/Tags";
import { normalizeTag } from "../lib/tags";
import { ClosesLine, ErrorNote, PriceChart, Skeleton, StatusBadge, YesNoBar } from "../components/bits";
import { SeriousBadge, useWarningInputs } from "../components/Warnings";
import { useData, useLoad } from "../lib/data";
import { cents, relative, usdCompact } from "../lib/format";
import { UTC } from "../lib/time";
import { useTimes } from "../lib/timezone";
import { DEFAULT_SORT, isTrading, marketSections, outcomeLabel, parseSort, SortKey, SORTS } from "../lib/marketlist";
import { headline, KIND_LABEL, sourcesLabel, sourcesOf } from "../lib/render";
import { ContextLine } from "../components/ContextLine";
import type { MarketFilter, MarketView, RuleKind } from "../lib/types";
import { listedByDefault, marketWarnings, WarningView } from "../lib/warnings";
import { scrollToSection } from "../lib/scroll";
import { CASH, CASH_MINT } from "../lib/cash";
import { marketTradingEnd } from "../lib/constants";
import { settledInvalidWords } from "../lib/invalid";
import { CardPosition, SettledMine, useMyPositions } from "../components/MyPosition";
import { holds, isMine, type MyPosition } from "../lib/mypositions";
import { pollVisible } from "../lib/visible";
import { useCardClick } from "../lib/cardclick";
import { FILM_URL } from "../lib/film";
import { StartHereStrip } from "../components/Onboarding";
import { FAST_TAG, isFast } from "../lib/onboarding";

/** The parts of the product, linked from the strip under the hero. */
const ECOSYSTEM: ReadonlyArray<{ to: string; label: string; note: string; icon: ReactNode }> = [
  { to: "/", label: "Markets", note: "Trade YES or NO in fair batches", icon: <Storefront size={20} aria-hidden /> },
  { to: "/create", label: "Create", note: "Open a market from a rule in code", icon: <Plus size={20} aria-hidden /> },
  { to: "/agents", label: "Agents", note: "Give an agent a budget it can't exceed", icon: <Robot size={20} aria-hidden /> },
  { to: "/portfolio", label: "Portfolio", note: "Your positions, orders and history", icon: <Wallet size={20} aria-hidden /> },
  { to: "/rewards", label: "Badges", note: "Earned on-chain for taking part", icon: <Medal size={20} aria-hidden /> },
  { to: "/get-involved", label: "Get involved", note: "Every way to take part", icon: <UsersThree size={20} aria-hidden /> },
  { to: "/build", label: "Build", note: "Open API, MCP server, SDK and CLI", icon: <Wrench size={20} aria-hidden /> },
  { to: "/whitepaper", label: "White paper", note: "How Predicant works, in full", icon: <BookOpenText size={20} aria-hidden /> },
  { to: "/health", label: "Health", note: "Live checks of this deployment", icon: <Heartbeat size={20} aria-hidden /> },
];

const REVIEWERS_URL = "https://github.com/metavert-io/predicant/blob/main/docs/REVIEWERS.md";

/** Settled markets listed before "Show all". */
const SETTLED_FIRST = 6;

const KINDS: Array<[RuleKind | "", string]> = [
  ["", "All kinds"],
  ["pyth_price", "Price"],
  ["web_proof", "Web proof"],
];

function Seg<T extends string>({ value, options, onChange, label }: { value: T; options: Array<[T, string]>; onChange: (v: T) => void; label: string }) {
  const i = Math.max(0, options.findIndex(([v]) => v === value));
  return (
    <div className="seg" role="group" aria-label={label}>
      <span className="seg__pill" style={{ width: `calc((100% - 6px) / ${options.length})`, transform: `translateX(${i * 100}%)` }} aria-hidden />
      {options.map(([v, l]) => (
        <button key={v} type="button" aria-pressed={v === value} onClick={() => onChange(v)}>
          {l}
        </button>
      ))}
    </div>
  );
}
export { Seg };

function MarketCard({ m, warnings, tag, mine }: { m: MarketView; warnings: WarningView[]; tag: string | null; mine?: MyPosition }) {
  const times = useTimes();
  const settled = m.status === "settled";
  // The title is the card's link; a plain click elsewhere on the card opens the market too,
  // unless it is selecting text (lib/cardclick.ts). Tag chips are links of their own.
  const click = useCardClick(`/m/${m.address}`);
  return (
    <article className={`card card--link card--click relative flex h-full min-w-0 flex-col p-5${holds(mine) ? " card--mine" : ""}`} data-testid="market-card" {...click}>
      <div className="flex items-center justify-between gap-3">
        <span className="label">{KIND_LABEL[m.rule_kind]}</span>
        <StatusBadge m={m} />
      </div>
      {warnings.some((w) => w.severity === "serious") && (
        <div className="mt-3">
          <SeriousBadge ws={warnings} />
        </div>
      )}
      {/* The question and the line under it share one height across cards, so the tags line up. */}
      <div className="mt-3 min-h-[8.75rem]">
        <h3 className="line-clamp-3 text-[20px] leading-[1.3]" style={{ letterSpacing: "-0.01em" }}>
          <Link to={`/m/${m.address}`} className="card__title" draggable={false} title={times.zone === UTC ? undefined : headline(m)}>
            {headline(m, { timeZone: times.zone })}
          </Link>
        </h3>
        <ContextLine m={m} className="mt-2 line-clamp-3 text-[14px] leading-snug text-soft" />
      </div>
      <TagChips tags={m.tags} current={tag} className="mt-3" />
      {m.rule_kind === "web_proof" && (
        <p className="num mt-2 truncate text-[13px] text-muted" title={sourcesOf(m).map((x) => x.url).join("\n")}>
          {sourcesLabel(m)} · {String(m.rule.threshold)} of {(m.rule.witnesses as string[]).length} witnesses
        </p>
      )}
      <div className="mt-auto pt-5">
        {settled ? (
          <p className="text-[15px] text-soft">
            {m.outcome === "invalid" ? `Settled INVALID: ${settledInvalidWords(m)}.` : `${m.outcome.toUpperCase()} won. Winning tokens pay 1 ${CASH} each.`}
          </p>
        ) : (
          <>
            <div className="flex items-end justify-between">
              <p>
                <span className="num text-[32px] leading-none">{cents(m.price_yes)}</span>
                <span className="ml-2 text-[14px] text-muted">YES market price</span>
              </p>
              {m.open_batch && (
                <span className="flex items-center gap-1.5 text-[13px] text-soft">
                  <span className="live-dot" aria-hidden /> batch open
                </span>
              )}
            </div>
            <div className="mt-3">
              <YesNoBar p={m.price_yes} />
            </div>
          </>
        )}
        {mine && <CardPosition m={m} p={mine} />}
        <div className="mt-4 flex items-center justify-between text-[13px] text-muted">
          <ClosesLine m={m} />
          <span className="num">{usdCompact(m.volume)} {CASH} traded</span>
        </div>
      </div>
    </article>
  );
}

/** One group of market cards under its own heading (Trading; Closed, awaiting the result). */
function MarketGroup({ id, title, count, note, empty, children }: { id: string; title: string; count: number; note?: string; empty?: string; children: ReactNode }) {
  return (
    <section className="mt-8 first:mt-0" aria-labelledby={`${id}-h`} data-testid={`group-${id}`}>
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
        <h3 id={`${id}-h`} className="flex items-baseline gap-3 text-[26px]">
          {title} <span className="num text-[17px] text-muted">{count}</span>
        </h3>
        {note && <p className="text-[14px] text-muted">{note}</p>}
      </div>
      {count === 0 && empty ? (
        <p className="mt-3 text-[15px] text-soft">{empty}</p>
      ) : (
        <div className="mt-4 grid gap-6 md:grid-cols-2 xl:grid-cols-3">{children}</div>
      )}
    </section>
  );
}

const OUTCOME_COLOR = { YES: "var(--yes)", NO: "var(--no)", INVALID: "var(--p-accent)", "–": "var(--p-muted)" } as const;

/** A settled market as one row: its question, the outcome, when it closed and what traded. */
function SettledRow({ m, first, mine }: { m: MarketView; first: boolean; mine?: MyPosition }) {
  const times = useTimes();
  const o = outcomeLabel(m);
  const click = useCardClick(`/m/${m.address}`);
  return (
    <li className={`card--click relative flex flex-wrap items-center gap-x-5 gap-y-1.5 px-5 py-4 transition-colors hover:bg-white/[.03] sm:flex-nowrap sm:px-6${first ? "" : " border-t border-line"}`} {...click}>
      <span className="num inline-flex w-[88px] shrink-0 items-center gap-1.5 text-[14px] font-medium" style={{ color: OUTCOME_COLOR[o] }}>
        <span className="h-1.5 w-1.5 rounded-full" style={{ background: OUTCOME_COLOR[o] }} aria-hidden />
        {o}
      </span>
      <Link to={`/m/${m.address}`} className="card__title min-w-0 flex-1 text-[16px] leading-snug max-sm:basis-full max-sm:order-first" draggable={false}>
        <span className="line-clamp-2">{headline(m, { timeZone: times.zone })}</span>
      </Link>
      {mine && isMine(mine) && <SettledMine p={mine} />}
      <span className="shrink-0 whitespace-nowrap text-[13px] text-muted" title={times.abs(m.close_ts)}>
        {/* A "before the deadline" market can settle YES before its close: not "Closed in 3 h". */}
        {m.close_ts > Date.now() / 1000 ? "Settled before its deadline" : `Closed ${relative(m.close_ts)}`}
      </span>
      <span className="num shrink-0 whitespace-nowrap text-[13px] text-muted sm:min-w-[150px] sm:text-right">
        {usdCompact(m.volume)} {CASH} traded
      </span>
    </li>
  );
}

function Featured({ m }: { m: MarketView }) {
  const times = useTimes();
  const { data: history } = useLoad((s) => s.history(m.address), [m.address], { market: m.address });
  const click = useCardClick(`/m/${m.address}`);
  return (
    <div className="card card--link card--click block p-5 sm:p-6" data-testid="featured" {...click}>
      <div className="flex items-center justify-between gap-3">
        <span className="label">{KIND_LABEL[m.rule_kind]} market</span>
        <StatusBadge m={m} />
      </div>
      <p className="mt-2 text-[18px] leading-snug">
        <Link to={`/m/${m.address}`} className="card__title" draggable={false}>
          {headline(m, { timeZone: times.zone })}
        </Link>
      </p>
      <ContextLine m={m} className="mt-1.5 line-clamp-2 text-[14px] leading-snug text-soft" />
      <div className="mt-4 flex items-baseline gap-3">
        <span className="num text-[44px] leading-none">{cents(m.price_yes)}</span>
        <span className="text-muted">YES market price</span>
      </div>
      <div className="mt-2">{history ? <PriceChart points={history} current={m.price_yes} height={170} /> : <Skeleton className="h-[150px]" />}</div>
    </div>
  );
}

/**
 * Wallets holding shares in a market that hasn't settled, across everyone, from the
 * gateway's records (refreshed each minute). undefined while loading, null without a gateway.
 */
function useOpenPositions(): number | null | undefined {
  const { totals } = useData();
  const [n, setN] = useState<number | null | undefined>(undefined);
  useEffect(() => {
    if (!totals) {
      setN(null);
      return;
    }
    let live = true;
    const load = () =>
      totals()
        .then((t) => {
          if (live) setN(t.open_positions);
        })
        .catch(() => {
          if (live) setN((v) => (v === undefined ? null : v));
        });
    void load();
    const stopPoll = pollVisible(load, 60_000);
    return () => {
      live = false;
      stopPoll();
    };
  }, [totals]);
  return n;
}

export function MarketsPage({ listOnly = false }: { listOnly?: boolean } = {}) {
  const [kind, setKind] = useState<RuleKind | "">("");
  const [q, setQ] = useState("");
  // The tag filter lives in the URL (?tag=nba), so a chip anywhere in the app links here.
  const [params, setParams] = useSearchParams();
  const rawTag = params.get("tag");
  const parsed = rawTag ? normalizeTag(rawTag) : null;
  const tag = parsed && "tag" in parsed ? parsed.tag : null;
  const setTag = (t: string | null) =>
    setParams(
      (p) => {
        const n = new URLSearchParams(p);
        if (t) n.set("tag", t);
        else n.delete("tag");
        return n;
      },
      { preventScrollReset: true },
    );
  // The sort lives in the URL too (?sort=volume), left out when it's the default.
  const sort = parseSort(params.get("sort"));
  const setSort = (k: SortKey) =>
    setParams(
      (p) => {
        const n = new URLSearchParams(p);
        if (k === DEFAULT_SORT) n.delete("sort");
        else n.set("sort", k);
        return n;
      },
      { preventScrollReset: true, replace: true },
    );
  // "Your markets" lives in the URL too (?mine=1): markets this wallet holds, or traded and has a result in.
  const mineOnly = params.get("mine") === "1";
  const setMineOnly = (on: boolean) =>
    setParams(
      (p) => {
        const n = new URLSearchParams(p);
        if (on) n.set("mine", "1");
        else n.delete("mine");
        return n;
      },
      { preventScrollReset: true, replace: true },
    );
  const myPositions = useMyPositions();
  const mineOf = (m: MarketView) => myPositions?.get(m.address);
  // Every status at once: the open sections and the Settled list come from one read.
  const filter: MarketFilter = { status: "", kind, q, tag: tag ?? undefined };
  const { data, error, loading, reload } = useLoad((s) => s.listMarkets(filter), [kind, q, tag], { market: "*" });
  const all = useLoad((s) => s.listMarkets({}), [], { market: "*" });
  const [showAll, setShowAll] = useShowAll();

  // The listing policy (docs/MARKET-POLICY.md): markets with a serious warning appear only under "Show all".
  const anyWeb = (all.data?.markets ?? []).some((m) => m.rule_kind === "web_proof") || (data?.markets ?? []).some((m) => m.rule_kind === "web_proof");
  const { witnesses, solPrice } = useWarningInputs(anyWeb);
  const warningsOf = useMemo(() => {
    const cache = new Map<string, WarningView[]>();
    return (m: MarketView) => {
      let w = cache.get(m.address);
      if (!w) cache.set(m.address, (w = marketWarnings(m, { witnesses, solPrice })));
      return w;
    };
  }, [witnesses, solPrice]);
  // Devnet lists everything, warnings on the cards (Jon, 2026-12-02): its demo
  // witnesses share one operator, so every web market would otherwise be hidden.
  const listsAll = config.cluster !== "mainnet-beta";
  const listed = (m: MarketView) => listsAll || listedByDefault(warningsOf(m));
  // Sources that don't filter by tag (an older gateway) still show only the tag's markets.
  // The five-minute markets (a new one every few minutes) have their own strip and tag; the main list leaves them out.
  const shownAll = (data?.markets ?? []).filter((m) => (showAll || listed(m)) && (!tag || (m.tags ?? []).includes(tag)) && (tag === FAST_TAG || !isFast(m)));
  const myCount = shownAll.filter((m) => isMine(mineOf(m))).length;
  const filteringMine = mineOnly && !!myPositions;
  const shown = filteringMine ? shownAll.filter((m) => isMine(mineOf(m))) : shownAll;
  const hidden = (data?.markets.length ?? 0) - shownAll.length;
  const sections = marketSections(shown, sort, Math.floor(Date.now() / 1000));
  const [allSettled, setAllSettled] = useState(false);
  const settledShown = allSettled ? sections.settled : sections.settled.slice(0, SETTLED_FIRST);

  const featured = useMemo(() => {
    const list = (all.data?.markets ?? []).filter((m) => config.cluster !== "mainnet-beta" || listedByDefault(warningsOf(m)));
    return list.filter((m) => m.status === "trading" && marketTradingEnd(m) > Date.now() / 1000).sort((a, b) => (b.open_batch ? 1 : 0) - (a.open_batch ? 1 : 0) || b.volume - a.volume)[0];
  }, [all.data, warningsOf]);
  // Counted the way the Trading list below counts (closed markets awaiting a result aren't trading).
  const tradingCount = (all.data?.markets ?? []).filter((m) => listed(m) && isTrading(m, Date.now() / 1000)).length;
  // Tags in use, most markets first: the tag filter's choices.
  const tagsInUse = useMemo(() => {
    const n = new Map<string, number>();
    for (const m of all.data?.markets ?? []) for (const t of m.tags ?? []) n.set(t, (n.get(t) ?? 0) + 1);
    return [...n.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 12).map(([t]) => t);
  }, [all.data]);
  // Arriving from a tag chip: bring the list into view.
  useEffect(() => {
    if (tag) scrollToSection("markets");
  }, [tag]);
  // Money in the markets: every vault holding the cash token (works without the gateway too).
  const held = (all.data?.markets ?? []).reduce((a, m) => a + (m.collateral_mint === CASH_MINT ? (m.vault_balance ?? 0) : 0), 0);
  const positions = useOpenPositions();

  return (
    <>
      {listOnly && <div className="pt-10" />}
      <section className="wrap grid items-start gap-10 pb-14 pt-12 lg:grid-cols-12 lg:pt-16" style={listOnly ? { display: "none" } : undefined}>
        <div className="enter lg:col-span-6">
          <h1 className="text-[44px] leading-[1.05] sm:text-[60px]">Prediction markets settled by code, for people and agents</h1>
          <p className="mt-6 max-w-[54ch] text-[18px] leading-relaxed text-soft">
            A whole prediction-market ecosystem on Solana. Anyone can open a market, no key can settle it, and the program checks the evidence
            itself. Trade YES or NO on game results, weather, exchange rates and token prices, or let an agent do it within a budget you set.
          </p>
          <div className="mt-8 flex flex-wrap gap-3">
            <a
              href="#/"
              className="btn btn--primary"
              onClick={(e) => {
                if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
                if (scrollToSection("markets")) e.preventDefault();
              }}
            >
              See open markets
              <svg className="m-arrow" viewBox="0 0 12 12" aria-hidden>
                <path d="M1 6h8" />
                <path d="M4.5 2.5 8 6l-3.5 3.5" />
              </svg>
            </a>
            <Link to="/create" className="btn btn--secondary">
              <Plus size={16} aria-hidden /> Create a market
            </Link>
            {FILM_URL && (
              <a href={FILM_URL} className="btn btn--secondary" target="_blank" rel="noopener noreferrer">
                <Play size={16} aria-hidden /> Watch the 3-minute film
              </a>
            )}
          </div>
          <dl className="mt-10 grid max-w-[520px] grid-cols-3 gap-6 border-t border-line pt-6">
            <div>
              <dt className="label">Trading</dt>
              <dd className="num m-0 mt-1 text-[24px]" data-testid="trading-count">
                {all.data ? tradingCount : "…"}
              </dd>
            </div>
            <div>
              <dt className="label">Open positions</dt>
              <dd className="num m-0 mt-1 text-[24px]">{positions === undefined ? "…" : positions === null ? "–" : positions.toLocaleString("en-US")}</dd>
            </div>
            <div>
              <dt className="label">In the markets</dt>
              <dd className="num m-0 mt-1 text-[24px]">{all.data ? `$${usdCompact(held)}` : "…"}</dd>
            </div>
          </dl>
        </div>
        <div className="min-w-0 lg:col-span-6">
          {featured ? (
            <Featured m={featured} />
          ) : all.data || all.error ? (
            <div className="card p-6">
              <p className="label">How a trade works</p>
              <ol className="mt-4 grid gap-4">
                {[
                  ["Your order joins a batch", "Orders collect for a few seconds, usually 10 slots, and nobody sees a better place in line."],
                  ["One price for the batch", "When the batch closes, every YES order fills at one price and every NO order at one minus it."],
                  ["Code settles the market", "A Pyth price or readings signed by the market's listed witnesses. No admin key exists."],
                ].map(([t, d], i) => (
                  <li key={t} className="grid grid-cols-[32px_1fr] gap-3">
                    <span className="num grid h-8 w-8 place-items-center rounded-sm text-[14px]" style={{ background: "rgb(255 255 255 / .08)" }}>
                      {i + 1}
                    </span>
                    <span>
                      <span className="block text-[17px]">{t}</span>
                      <span className="mt-0.5 block text-[15px] text-soft">{d}</span>
                    </span>
                  </li>
                ))}
              </ol>
            </div>
          ) : (
            <Skeleton className="h-[360px] w-full" />
          )}
        </div>
      </section>

      <StartHereStrip />

      <section className="wrap pb-12" aria-labelledby="ecosystem-title" style={listOnly ? { display: "none" } : undefined}>
        <h2 id="ecosystem-title" className="text-[22px] sm:text-[26px]">
          One ecosystem, all of it live on {config.cluster === "mainnet-beta" ? "Solana" : config.cluster}
        </h2>
        <p className="mt-2 text-[14px] leading-relaxed text-muted">
          Built from scratch during the Solana Perps and Prediction Markets hackathon. See the{" "}
          <a className="link text-soft" href={REVIEWERS_URL} target="_blank" rel="noopener noreferrer">
            guide for reviewers
          </a>
          .
        </p>
        <ul className="mt-5 grid grid-cols-2 gap-3 sm:grid-cols-3">
          {ECOSYSTEM.map((e) => (
            <li key={e.to} className="min-w-0">
              <Link
                to={e.to}
                className="card h-full p-4"
                onClick={(ev) => {
                  if (e.to !== "/" || ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.button !== 0) return;
                  if (scrollToSection("markets")) ev.preventDefault();
                }}
              >
                <span className="flex min-w-0 flex-col gap-2 sm:flex-row sm:items-start sm:gap-3">
                  <span className="text-muted sm:mt-0.5">{e.icon}</span>
                  <span className="grid min-w-0 gap-0.5">
                    <span className="text-[16px] font-medium leading-snug">{e.label}</span>
                    <span className="text-[13px] leading-snug text-muted sm:text-[14px]">{e.note}</span>
                  </span>
                </span>
              </Link>
            </li>
          ))}
        </ul>
      </section>

      <section id="markets" className="wrap scroll-mt-24 pt-6">
        <div className="flex flex-wrap items-end justify-between gap-4">
          <h2 className="text-[34px] sm:text-[44px]">Markets</h2>
          <label className="relative block w-full sm:w-[300px]">
            <span className="sr-only">Search markets</span>
            <MagnifyingGlass size={18} className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted" aria-hidden />
            <input className="input pl-10" placeholder="Search" value={q} onChange={(e) => setQ(e.target.value)} />
          </label>
        </div>
        <div className="mt-6 flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-2 max-sm:w-full">
            <span className="shrink-0 text-[14px] font-medium text-soft">Sort by</span>
            <select className="input h-11 w-auto min-w-[190px] max-sm:flex-1 sm:h-10" value={sort} onChange={(e) => setSort(parseSort(e.target.value))} data-testid="market-sort">
              {SORTS.map(([k, l]) => (
                <option key={k} value={k}>
                  {l}
                </option>
              ))}
            </select>
          </label>
          <div className="flex flex-wrap gap-2" role="group" aria-label="Kind">
            {KINDS.map(([k, l]) => (
              <button
                key={k}
                type="button"
                aria-pressed={kind === k}
                onClick={() => setKind(k)}
                className="h-10 rounded-md border px-3.5 text-[14px] font-medium transition-colors"
                style={{
                  borderColor: kind === k ? "var(--p-ink)" : "var(--line)",
                  color: kind === k ? "var(--p-ink)" : "var(--soft)",
                  background: kind === k ? "rgb(255 255 255 / .06)" : "transparent",
                }}
              >
                {l}
              </button>
            ))}
          </div>
          {(tag || tagsInUse.length > 0) && (
            <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label="Tag">
              {tag && !tagsInUse.includes(tag) && (
                <Link className="tag" to={tagHref(tag)} aria-current="true">
                  {tag}
                </Link>
              )}
              {tagsInUse.map((t) => (
                <Link key={t} className="tag" to={t === tag ? { pathname: "/", search: "" } : tagHref(t)} aria-current={t === tag ? "true" : undefined} title={t === tag ? `Show every tag` : `Markets tagged ${t}`}>
                  {t}
                </Link>
              ))}
              {tag && (
                <button type="button" className="btn btn--secondary btn--sm ml-1 gap-1.5" onClick={() => setTag(null)}>
                  <X size={13} aria-hidden /> Clear tag
                </button>
              )}
            </div>
          )}
          {myPositions && (myCount > 0 || mineOnly) && (
            <button
              type="button"
              aria-pressed={mineOnly}
              onClick={() => setMineOnly(!mineOnly)}
              className="flex h-10 items-center gap-2 rounded-md border px-3.5 text-[14px] font-medium transition-colors"
              style={{
                borderColor: mineOnly ? "var(--p-accent)" : "color-mix(in oklab, var(--p-accent) 40%, var(--line))",
                color: mineOnly ? "var(--p-accent)" : "var(--soft)",
                background: mineOnly ? "color-mix(in oklab, var(--p-accent) 10%, transparent)" : "transparent",
              }}
              data-testid="mine-filter"
            >
              <Wallet size={15} aria-hidden /> Your markets <span className="num text-muted">{myCount}</span>
            </button>
          )}
          {!listsAll && (
            <button
              type="button"
              aria-pressed={showAll}
              onClick={() => setShowAll(!showAll)}
              className="h-10 rounded-md border px-3.5 text-[14px] font-medium transition-colors sm:ml-auto"
              style={{
                borderColor: showAll ? "var(--p-ink)" : "var(--line)",
                color: showAll ? "var(--p-ink)" : "var(--soft)",
                background: showAll ? "rgb(255 255 255 / .06)" : "transparent",
              }}
            >
              {showAll ? "Showing all markets" : hidden > 0 ? `Show all (${hidden} more)` : "Show all"}
            </button>
          )}
        </div>
        <p className="mt-3 max-w-[80ch] text-[14px] text-muted">
          {listsAll
            ? "On devnet every market is listed; read the warnings on each card. On mainnet, markets with a serious warning would appear only under Show all. "
            : showAll
              ? "Including markets with a serious warning: someone could decide, void or stall their outcome. "
              : "Markets with a serious warning are left out of this list. "}
          <Link className="link" to="/policy">
            How this app chooses markets
          </Link>
        </p>

        <div className="mt-6">
          {error && !data ? (
            <ErrorNote error={error} onRetry={reload} />
          ) : loading && !data ? (
            <div className="grid gap-6 md:grid-cols-2 xl:grid-cols-3">
              {[0, 1, 2].map((i) => (
                <Skeleton key={i} className="h-[260px]" />
              ))}
            </div>
          ) : data && shown.length === 0 ? (
            <div className="card p-8">
              <p className="text-[18px]">
                {filteringMine && shownAll.length > 0 ? "You have no positions in the markets these filters show." : hidden > 0 ? `${hidden} market${hidden === 1 ? "" : "s"} match, all with a serious warning.` : tag ? `No markets tagged ${tag} match these filters.` : "No markets match these filters."}
              </p>
              <p className="mt-2 text-soft">
                {hidden > 0 ? "Choose Show all to see them with their warnings, or create a market with independent witnesses." : `Try another kind, or create the first one: it takes two transactions and a few ${CASH} of liquidity.`}
              </p>
              <Link to="/create" className="btn btn--secondary mt-5">
                Create a market
              </Link>
            </div>
          ) : (
            <>
              <MarketGroup id="trading" title="Trading" count={sections.trading.length} empty="Nothing taking orders matches these filters right now.">
                {sections.trading.map((m) => (
                  <MarketCard key={m.address} m={m} warnings={warningsOf(m)} tag={tag} mine={mineOf(m)} />
                ))}
              </MarketGroup>
              {sections.awaiting.length > 0 && (
                <MarketGroup id="awaiting" title="Closed, awaiting the result" count={sections.awaiting.length} note="Orders have stopped. Each one settles from the reading its rule names.">
                  {sections.awaiting.map((m) => (
                    <MarketCard key={m.address} m={m} warnings={warningsOf(m)} tag={tag} mine={mineOf(m)} />
                  ))}
                </MarketGroup>
              )}
              {!listOnly && sections.settled.length > 0 && (
                <section className="mt-14" aria-labelledby="settled-h" data-testid="settled">
                  <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
                    <h3 id="settled-h" className="flex items-baseline gap-3 text-[26px]">
                      Settled <span className="num text-[17px] text-muted">{sections.settled.length}</span>
                    </h3>
                    <p className="text-[14px] text-muted">Latest first. A winning token pays 1 {CASH}; INVALID pays each YES token the market's averaged closing price and each NO token the rest (half each in older markets).</p>
                  </div>
                  <ul className="card mt-4">
                    {settledShown.map((m, i) => (
                      <SettledRow key={m.address} m={m} first={i === 0} mine={mineOf(m)} />
                    ))}
                  </ul>
                  {sections.settled.length > SETTLED_FIRST && (
                    <div className="mt-4 flex justify-center">
                      <button type="button" className="btn btn--secondary max-sm:w-full" aria-expanded={allSettled} onClick={() => setAllSettled(!allSettled)}>
                        {allSettled ? "Show fewer" : `Show all ${sections.settled.length} settled markets`}
                      </button>
                    </div>
                  )}
                </section>
              )}
            </>
          )}
        </div>
      </section>
    </>
  );
}

const SHOW_ALL_KEY = "predicant.showAll";

/** The "Show all" choice, remembered on this device. */
function useShowAll(): [boolean, (v: boolean) => void] {
  const [v, setV] = useState(() => {
    try {
      return localStorage.getItem(SHOW_ALL_KEY) === "1";
    } catch {
      return false;
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem(SHOW_ALL_KEY, v ? "1" : "0");
    } catch {
      /* storage blocked */
    }
  }, [v]);
  return [v, setV];
}
