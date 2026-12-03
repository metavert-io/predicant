import { config } from "../lib/config";
import { MagnifyingGlass, Plus, X } from "@phosphor-icons/react";
import { useEffect, useMemo, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { TagChips, tagHref } from "../components/Tags";
import { normalizeTag } from "../lib/tags";
import { closesLine, ErrorNote, PriceChart, Skeleton, StatusBadge, YesNoBar } from "../components/bits";
import { SeriousBadge, useWarningInputs } from "../components/Warnings";
import { useLoad } from "../lib/data";
import { cents, usdCompact } from "../lib/format";
import { headline, KIND_LABEL, sourcesLabel, sourcesOf } from "../lib/render";
import type { MarketFilter, MarketView, RuleKind } from "../lib/types";
import { listedByDefault, marketWarnings, WarningView } from "../lib/warnings";
import { scrollToSection } from "../lib/scroll";
import { CASH } from "../lib/cash";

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

function MarketCard({ m, warnings, tag }: { m: MarketView; warnings: WarningView[]; tag: string | null }) {
  const settled = m.status === "settled";
  // The title is the card's link, stretched over the card, so the tag chips can be links of their own.
  return (
    <article className="card card--link relative flex h-full min-w-0 flex-col p-5">
      <div className="flex items-center justify-between gap-3">
        <span className="label">{KIND_LABEL[m.rule_kind]}</span>
        <StatusBadge m={m} />
      </div>
      {warnings.some((w) => w.severity === "serious") && (
        <div className="mt-3">
          <SeriousBadge ws={warnings} />
        </div>
      )}
      <h3 className="mt-3 line-clamp-3 min-h-[3.9em] text-[20px] leading-[1.3]" style={{ letterSpacing: "-0.01em" }}>
        <Link to={`/m/${m.address}`} className="card__link text-inherit no-underline">
          {headline(m)}
        </Link>
      </h3>
      <TagChips tags={m.tags} current={tag} className="mt-3" />
      {m.rule_kind === "web_proof" && (
        <p className="num mt-2 truncate text-[13px] text-muted" title={sourcesOf(m).map((x) => x.url).join("\n")}>
          {sourcesLabel(m)} · {String(m.rule.threshold)} of {(m.rule.witnesses as string[]).length} witnesses
        </p>
      )}
      <div className="mt-auto pt-5">
        {settled ? (
          <p className="text-[15px] text-soft">
            {m.outcome === "invalid" ? "Settled INVALID: every token pays half." : `${m.outcome.toUpperCase()} won. Winning tokens pay 1 ${CASH} each.`}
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
        <div className="mt-4 flex items-center justify-between text-[13px] text-muted">
          <span>{closesLine(m)}</span>
          <span className="num">{usdCompact(m.volume)} {CASH} traded</span>
        </div>
      </div>
    </article>
  );
}

function Featured({ m }: { m: MarketView }) {
  const { data: history } = useLoad((s) => s.history(m.address), [m.address], { market: m.address });
  return (
    <Link to={`/m/${m.address}`} className="card block p-5 sm:p-6">
      <div className="flex items-center justify-between gap-3">
        <span className="label">{KIND_LABEL[m.rule_kind]} market</span>
        <StatusBadge m={m} />
      </div>
      <p className="mt-2 text-[18px] leading-snug">{headline(m)}</p>
      <div className="mt-4 flex items-baseline gap-3">
        <span className="num text-[44px] leading-none">{cents(m.price_yes)}</span>
        <span className="text-muted">YES market price</span>
      </div>
      <div className="mt-2">{history ? <PriceChart points={history} current={m.price_yes} height={170} /> : <Skeleton className="h-[150px]" />}</div>
    </Link>
  );
}

export function MarketsPage() {
  const [status, setStatus] = useState<"open" | "settled" | "">("open");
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
  const filter: MarketFilter = { status, kind, q, tag: tag ?? undefined };
  const { data, error, loading, reload } = useLoad((s) => s.listMarkets(filter), [status, kind, q, tag], { market: "*" });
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
  const shown = (data?.markets ?? []).filter((m) => (showAll || listed(m)) && (!tag || (m.tags ?? []).includes(tag)));
  const hidden = (data?.markets.length ?? 0) - shown.length;

  const featured = useMemo(() => {
    const list = (all.data?.markets ?? []).filter((m) => config.cluster !== "mainnet-beta" || listedByDefault(warningsOf(m)));
    return list.filter((m) => m.status === "trading" && m.close_ts > Date.now() / 1000).sort((a, b) => (b.open_batch ? 1 : 0) - (a.open_batch ? 1 : 0) || b.volume - a.volume)[0];
  }, [all.data, warningsOf]);
  const openCount = (all.data?.markets ?? []).filter((m) => m.status !== "settled").length;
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
  const volume = (all.data?.markets ?? []).reduce((a, m) => a + m.volume, 0);

  return (
    <>
      <section className="wrap grid items-start gap-10 pb-14 pt-12 lg:grid-cols-12 lg:pt-16">
        <div className="enter lg:col-span-6">
          <h1 className="text-[44px] leading-[1.05] sm:text-[60px]">Prediction markets on Solana, settled by code</h1>
          <p className="mt-6 max-w-[54ch] text-[18px] leading-relaxed text-soft">
            Buy YES or NO on prices and public web data like game results. Orders clear in batches every few seconds at one price for the batch, and
            every outcome follows from a reading fixed in the market's rule: no admin key, no discretionary adjudication.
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
          </div>
          <dl className="mt-10 grid max-w-[520px] grid-cols-3 gap-6 border-t border-line pt-6">
            <div>
              <dt className="label">Open markets</dt>
              <dd className="num m-0 mt-1 text-[24px]">{all.data ? openCount : "…"}</dd>
            </div>
            <div>
              <dt className="label">Traded, all time</dt>
              <dd className="num m-0 mt-1 text-[24px]">{all.data ? usdCompact(volume) : "…"}</dd>
            </div>
            <div>
              <dt className="label">Admin keys</dt>
              <dd className="num m-0 mt-1 text-[24px]">0</dd>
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
          <Seg
            label="Status"
            value={status}
            onChange={setStatus}
            options={[
              ["open", "Open"],
              ["settled", "Settled"],
              ["", "All"],
            ]}
          />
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
                {hidden > 0 ? `${hidden} market${hidden === 1 ? "" : "s"} match, all with a serious warning.` : tag ? `No markets tagged ${tag} match these filters.` : "No markets match these filters."}
              </p>
              <p className="mt-2 text-soft">
                {hidden > 0 ? "Choose Show all to see them with their warnings, or create a market with independent witnesses." : `Try another kind, or create the first one: it takes two transactions and a few ${CASH} of liquidity.`}
              </p>
              <Link to="/create" className="btn btn--secondary mt-5">
                Create a market
              </Link>
            </div>
          ) : (
            <div className="grid gap-6 md:grid-cols-2 xl:grid-cols-3">
              {shown.map((m) => (
                <MarketCard key={m.address} m={m} warnings={warningsOf(m)} tag={tag} />
              ))}
            </div>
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
