import { Pause, Play } from "@phosphor-icons/react";
import { useMemo, useState } from "react";
import { Link } from "react-router";
import { useLoad } from "../lib/data";
import { ErrorNote, Skeleton, Stat } from "../components/bits";
import { FeedTrades, useTradeFeed } from "../components/Trades";
import { CASH } from "../lib/cash";
import { usdCompact } from "../lib/format";
import { feedRows, isListed } from "../lib/listing";
import type { RuleKind } from "../lib/types";
import { Seg } from "./Markets";

const KINDS: Array<[RuleKind | "", string]> = [
  ["", "All markets"],
  ["pyth_price", "Price"],
  ["web_proof", "Web proof"],
];

export function LivePage() {
  const [kind, setKind] = useState<RuleKind | "">("");
  const [paused, setPaused] = useState(false);
  const feed = useTradeFeed({ kind, limit: 60, paused });
  const s = feed.summary;
  // The markets, so each row names its market by its headline (a minute old is fine for names).
  const noFeed = feed.state === "none";
  // Every market, also those lists leave out, so their trades can be left out of the feed too.
  const list = useLoad(noFeed ? null : (src) => src.listMarkets({ includeHidden: true }), [noFeed], { refreshMs: 60_000 });
  const markets = useMemo(() => new Map((list.data?.markets ?? []).map((m) => [m.address, m])), [list.data]);
  const hidden = useMemo(() => new Set((list.data?.markets ?? []).filter((m) => !isListed(m)).map((m) => m.address)), [list.data]);
  const rows = useMemo(() => feedRows(feed.rows, hidden), [feed.rows, hidden]);

  return (
    <div className="wrap pb-8 pt-10">
      <div className="enter">
        <h1 className="flex items-center gap-4 text-[40px] sm:text-[56px]">
          Live trades
          {feed.state === "ready" && <span className={paused ? "h-2 w-2 rounded-full bg-[var(--p-muted)]" : "live-dot"} aria-hidden />}
        </h1>
        <p className="mt-3 max-w-[64ch] text-[17px] text-soft">
          Every order on Predicant as it's placed, and what happened to it when its batch cleared: filled at the batch's one price for its side, or refunded if it was
          left out.
        </p>
      </div>

      {feed.state === "none" ? (
        <div className="card mt-8 max-w-[720px] p-6">
          <p className="text-[18px]">The live feed needs a gateway</p>
          <p className="mt-2 text-soft">
            This page is reading Solana directly. A Predicant gateway follows the program's transactions and streams every order as it lands; switch the data source to
            the gateway (the switch in the header) or run one yourself. Each market's page still shows its recent batches.
          </p>
          <Link to="/" className="btn btn--secondary mt-5">
            See open markets
          </Link>
        </div>
      ) : (
        <>
          <div className="card mt-8 grid grid-cols-1 gap-6 p-6 sm:grid-cols-3">
            <Stat label="Trades, last hour" value={s ? s.trades_1h.toLocaleString("en-US") : "…"} sub="Orders placed, not counting refunds" />
            <Stat label="Volume, last 24 hours" value={s ? `${usdCompact(s.volume_24h)} ${CASH}` : "…"} sub="Filled orders" />
            <Stat label="Active traders, last 24 hours" value={s ? s.traders_24h.toLocaleString("en-US") : "…"} sub="Addresses that placed an order" />
          </div>

          <div className="mt-8 flex flex-wrap items-center justify-between gap-3">
            <Seg value={kind} options={KINDS} onChange={setKind} label="Market kind" />
            <button type="button" className="btn btn--secondary btn--sm" aria-pressed={paused} onClick={() => setPaused((p) => !p)}>
              {paused ? <Play size={16} aria-hidden /> : <Pause size={16} aria-hidden />}
              {paused ? (feed.waiting > 0 ? `Resume (${feed.waiting} new)` : "Resume") : "Pause"}
            </button>
          </div>

          <div className="mt-4">
            {feed.state === "loading" ? (
              <Skeleton className="h-[360px]" />
            ) : feed.state === "error" && !rows.length ? (
              <ErrorNote error={`Trades couldn't load: ${feed.error}`} />
            ) : rows.length === 0 ? (
              <div className="card p-6">
                <p className="text-soft">{kind ? "No trades on this kind of market yet." : "No trades yet."} New orders appear here the moment they land.</p>
              </div>
            ) : (
              <div className="card" aria-live="off">
                <FeedTrades rows={rows} fresh={feed.fresh} markets={markets} />
              </div>
            )}
          </div>

          {feed.more && rows.length > 0 && (
            <div className="mt-5 flex justify-center">
              <button type="button" className="btn btn--secondary" disabled={feed.loadingMore} onClick={feed.loadMore}>
                {feed.loadingMore ? "Loading…" : "Show older trades"}
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}
