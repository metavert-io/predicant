import { Coins, Eye, Globe, ShieldWarning, UsersThree } from "@phosphor-icons/react";
import { ReactNode, useMemo } from "react";
import { Link } from "react-router";
import { ErrorNote, ExplorerLink, Skeleton, Stat } from "../components/bits";
import { CliCommand, SourceReadingsBar } from "../components/WebProof";
import { dollars, PayoffCards, PayoffTable, solText } from "../components/WitnessPayoff";
import { CASH } from "../lib/cash";
import { config } from "../lib/config";
import { useLoad, useSlot } from "../lib/data";
import { slotsToSeconds } from "../lib/format";
import { cashValue, DEFAULT_WITNESS_FEE, ListingPace, listingPace, MIN_WITNESS_STAKE, UNBOND_SLOTS } from "../lib/payoff";
import { headline } from "../lib/render";
import type { MarketView, WitnessBoardView } from "../lib/types";
import { useTimeZone } from "../lib/timezone";

function PageHead({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return (
    <header className="enter max-w-[820px]">
      <p className="label flex items-center gap-2">{icon} Web proofs</p>
      <h1 className="mt-3 text-[40px] leading-[1.05] sm:text-[56px]">{title}</h1>
      <div className="mt-4 text-[18px] leading-relaxed text-soft">{children}</div>
    </header>
  );
}


/** "0.25", "1.5": a fee or count without trailing noise. */
function num(n: number, digits = 2): string {
  return n.toLocaleString("en-US", { maximumFractionDigits: digits });
}

/** The explainer: what running a witness pays and what it puts at risk, with this cluster's numbers. */
export function EarnsAndRisks({ pace }: { pace: ListingPace | null }) {
  const fee = pace?.meanFeeUsd ?? DEFAULT_WITNESS_FEE / 1e6;
  const unbondDays = Math.round(slotsToSeconds(UNBOND_SLOTS) / 86_400);
  return (
    <section className="mt-10" aria-labelledby="earns">
      <h2 id="earns" className="text-[28px]">
        What a witness earns and risks
      </h2>
      <div className="mt-4 grid gap-6 lg:grid-cols-2">
        <div className="card min-w-0 p-5 sm:p-6">
          <p className="label flex items-center gap-2">
            <Coins size={15} aria-hidden /> Earns
          </p>
          <p className="mt-2">
            <span className="num text-[32px] leading-none">
              {num(fee)} {CASH}
            </span>
            <span className="ml-2 text-soft">per paid reading</span>
          </p>
          <ul className="mt-4 grid list-none gap-3 p-0 text-[15px] leading-relaxed text-soft">
            <li>
              Each web market that lists a witness pays it once, for one signed reading taken on time. Any result counts, a failed fetch included. The fee goes to the
              operator's wallet.
            </li>
            <li data-testid="pace">
              {pace == null ? (
                "Counting recent markets…"
              ) : pace.webMarkets === 0 ? (
                `No web market was created in the last ${pace.days} days.`
              ) : (
                <>
                  In the last {pace.days} days, <span className="num text-ink">{pace.webMarkets}</span> web market{pace.webMarkets === 1 ? "" : "s"} listed{" "}
                  <span className="num text-ink">{num(pace.meanListed, 1)}</span> witnesses each on average. A witness listed in all of them was paid{" "}
                  <span className="num text-ink">{dollars(pace.perWitnessUsd)}</span>.
                </>
              )}
            </li>
            <li>
              Price markets list witnesses for their opening checks (volume and price) but pay no fee
              {pace && pace.priceMarkets > 0 ? ` (${pace.priceMarkets} in the last ${pace.days} days)` : ""}.
            </li>
            {config.cluster !== "mainnet-beta" && <li>On {config.cluster} the fees are in {CASH}, a test dollar: the returns below show how the pay works, not real income.</li>}
          </ul>
        </div>
        <div className="card min-w-0 p-5 sm:p-6">
          <p className="label flex items-center gap-2">
            <ShieldWarning size={15} aria-hidden /> Risks
          </p>
          <p className="mt-2">
            <span className="num text-[32px] leading-none">{num(MIN_WITNESS_STAKE / 1e9)} SOL</span>
            <span className="ml-2 text-soft">minimum stake</span>
          </p>
          <ul className="mt-4 grid list-none gap-3 p-0 text-[15px] leading-relaxed text-soft">
            <li>
              The stake is locked while markets need the witness. After its operator unbonds, it unlocks about {unbondDays} days later, and not before the last market that
              lists it is done. The operator chooses how far ahead a market may tie it up (60 days unless set).
            </li>
            <li>
              <span className="text-ink">One thing costs the whole stake:</span> signing two different readings of the same fetch (same URL, check and second). Whoever
              shows both signatures gets half; the other half is burned. The witness service never signs twice for one fetch.
            </li>
            <li>
              A wrong reading on its own is not slashed today. Markets guard against it with numbers instead: f + 1 opposite readings make a claim settle INVALID.
            </li>
            <li>The stake is SOL, so its dollar value moves with SOL's price.</li>
          </ul>
        </div>
      </div>
      <p className="mt-4 text-[14px] text-muted">Staking behind someone else's witness (delegation) is planned. Today each operator stakes their own SOL.</p>
    </section>
  );
}

const BASIS_NOTE: Record<WitnessBoardView["earnings"], string | null> = {
  events: null,
  receipts: "Read straight from Solana: earnings count each witness-pay receipt as one fee. Payment times and results need the gateway.",
  none: "Read straight from Solana: earnings need the gateway, which indexes past payments.",
  demo: "Demo data.",
};

export function WitnessesPage() {
  const { data, error, loading, reload } = useLoad((s) => s.witnessBoard(), [], { refreshMs: 30_000 });
  const markets = useLoad((s) => s.listMarkets({}), [], { refreshMs: 60_000 });
  const slot = useSlot(5000);
  const nowSecs = Math.floor(Date.now() / 1000);
  const list = data?.witnesses ?? [];
  const active = list.filter((w) => w.active);
  const staked = list.reduce((a, w) => a + (w.slashed ? 0 : w.stake), 0);
  const solUsd = data?.sol_usd ?? null;
  const pace = useMemo(() => (markets.data ? listingPace(markets.data.markets, Math.floor(Date.now() / 1000)) : null), [markets.data]);
  const earnedRows = list.map((w) => cashValue(w.payoff?.earned));
  const earnedKnown = data != null && data.earnings !== "none" && earnedRows.every((r) => r != null);
  const earnedTotal = earnedRows.reduce((a, r) => a + (r?.usd ?? 0), 0);
  const readings = list.reduce((a, w) => a + (w.payoff?.paid_readings ?? 0), 0);
  const backed = new Set(list.flatMap((w) => w.payoff?.backing.addresses ?? []));
  // Price markets list witnesses only for their opening checks, so only web markets' money counts as backed.
  const backedPrice = markets.data ? markets.data.markets.filter((m) => backed.has(m.address) && m.rule_kind !== "web_proof").length : 0;
  const backedMoney = markets.data ? markets.data.markets.filter((m) => backed.has(m.address) && m.rule_kind === "web_proof").reduce((a, m) => a + (cashValue([{ mint: m.collateral_mint, decimals: m.collateral_decimals, amount: m.vault_balance ?? 0 }])?.usd ?? 0), 0) : null;
  const ctx = { slot, nowSecs };
  return (
    <div className="wrap pb-8 pt-10">
      <PageHead icon={<UsersThree size={16} aria-hidden />} title="Witness registry">
        A witness is a key that fetches a public page, applies a market's check and signs what it saw. Anyone can run one. Each market lists the witnesses it trusts when it is
        created and declares how many may be faulty: n witnesses tolerate f with n ≥ 3f + 1, a claim needs n − f signatures, and f + 1 opposite readings in its challenge window
        make it INVALID.
      </PageHead>

      <section className="mt-10 grid grid-cols-2 gap-5 border-y border-line py-6 sm:grid-cols-4" aria-label="Totals">
        <Stat label="Registered" value={data ? list.length : "…"} sub={data ? `${active.length} can be listed now` : undefined} />
        <Stat label="Staked" value={data ? `${solText(staked / 1e9)} SOL` : "…"} sub={solUsd != null ? `≈ ${dollars((staked / 1e9) * solUsd)} at ${dollars(solUsd)} a SOL` : "Locked while markets need them"} />
        <Stat
          label="Paid to witnesses"
          value={!data ? "…" : earnedKnown ? dollars(earnedTotal) : "Needs the gateway"}
          sub={earnedKnown ? `${readings.toLocaleString("en-US")} paid reading${readings === 1 ? "" : "s"}` : undefined}
        />
        <Stat
          label="Backing now"
          value={data ? `${backed.size} market${backed.size === 1 ? "" : "s"}` : "…"}
          sub={backedMoney != null && backed.size ? `${dollars(backedMoney)} in ${backedPrice ? "the web ones" : "them"}` : "Not settled yet, listing a witness"}
        />
      </section>

      <EarnsAndRisks pace={pace} />

      <section className="mt-10" aria-labelledby="registry">
        <h2 id="registry" className="text-[28px]">
          Every registered witness
        </h2>
        <p className="mt-2 max-w-[70ch] text-[15px] text-soft">
          Stake at today's SOL price, what each has been paid, and what that is as a share of its stake. The yearly figure is a rough guide from how long it has been registered.
        </p>
        <div className="mt-4">
          {error && !data ? (
            <ErrorNote error={error} onRetry={reload} />
          ) : loading && !data ? (
            <Skeleton className="h-[260px]" />
          ) : !list.length ? (
            <div className="card p-6 text-soft">No witness is registered on this cluster yet.</div>
          ) : (
            <>
              <div className="card hidden p-2 sm:p-4 lg:block">
                <PayoffTable board={data!} ctx={ctx} />
              </div>
              <div className="lg:hidden">
                <PayoffCards board={data!} ctx={ctx} />
              </div>
              {BASIS_NOTE[data!.earnings] && <p className="mt-3 text-[13px] text-muted">{BASIS_NOTE[data!.earnings]}</p>}
            </>
          )}
        </div>
      </section>

      <section className="mt-10 grid gap-6 lg:grid-cols-2" aria-labelledby="run">
        <div className="card min-w-0 p-5 sm:p-6">
          <h2 id="run" className="text-[24px]">
            Run a witness
          </h2>
          <p className="mt-2 text-soft">
            Make a key, run the witness service at a public https address, then register it with a stake of at least 0.1 SOL. Your wallet becomes its operator.
          </p>
          <div className="mt-4 grid gap-2">
            <CliCommand cmd="predicant witness keygen witness.key" />
            <CliCommand cmd='predicant witness register --key-file witness.key --name "My witness" --endpoint https://witness.example --stake 0.5 --max-obligation-days 60' />
          </div>
          <p className="mt-3 text-[14px] text-muted">
            Markets that list your witness fund a fixed fee for it, paid once to your operator wallet for a timely signed reading of any result, a failed fetch included (
            <span className="num">predicant pay-witnesses &lt;market&gt;</span>).
          </p>
          <p className="mt-3 text-[14px] text-muted">
            To stop, unbond: the witness leaves new markets at once, and its stake unlocks after 7 days and once every market it served is done.
          </p>
        </div>
        <div className="card min-w-0 p-5 sm:p-6">
          <h2 className="text-[24px]">What a witness signs</h2>
          <p className="mt-2 text-soft">
            The exact URL and check, when it fetched the page, the HTTP status, the SHA-256 of the body, the value it found and the result. The program rebuilds that statement
            for every reading in a market's evidence and checks the signature itself, so a witness can't sign one thing and be credited with another.
          </p>
          <pre className="code mt-4 text-[13px]">{`statement = { version: 2, url, check, fetched_at,
              http_status, content_sha256, extracted, result }
digest    = keccak256("predicant-witness-statement-v2" ‖ borsh(statement))
signer    = secp256k1_recover(digest, signature)   // must be listed`}</pre>
        </div>
      </section>
    </div>
  );
}

interface SiteUse {
  host: string;
  /** Web markets that settle by readings of this site. */
  settles: MarketView[];
  /** Price markets whose opening checks (volume, price) may read it. */
  opens: MarketView[];
}

function hostOf(u: string): string | null {
  try {
    return new URL(u).host;
  } catch {
    return null;
  }
}

/** Every site the listed markets read, from their rules. */
function sitesFromMarkets(markets: MarketView[]): Map<string, SiteUse> {
  const out = new Map<string, SiteUse>();
  const use = (host: string | null) => {
    if (!host) return null;
    let u = out.get(host);
    if (!u) out.set(host, (u = { host, settles: [], opens: [] }));
    return u;
  };
  for (const m of markets) {
    if (m.rule_kind === "web_proof") {
      const urls = m.rule.sources?.length ? m.rule.sources.map((x) => x.url) : m.rule.url ? [m.rule.url] : [];
      for (const host of new Set(urls.map(hostOf))) use(host)?.settles.push(m);
    } else if (m.rule_kind === "pyth_price") {
      for (const host of new Set((m.rule.volume_sources ?? []).map(hostOf))) use(host)?.opens.push(m);
    }
  }
  return out;
}

function MarketList({ label, markets }: { label: string; markets: MarketView[] }) {
  const { zone } = useTimeZone();
  if (!markets.length) return null;
  const shown = markets.slice(0, 4);
  return (
    <div className="mt-4">
      <p className="label">
        {label} ({markets.length})
      </p>
      <ul className="mt-1.5 grid gap-1 text-[14px]">
        {shown.map((m) => (
          <li key={m.address} className="truncate">
            <Link className="link" to={`/m/${m.address}`}>
              {headline(m, { timeZone: zone })}
            </Link>
          </li>
        ))}
        {markets.length > shown.length && <li className="text-muted">and {markets.length - shown.length} more</li>}
      </ul>
    </div>
  );
}

export function SourcesPage() {
  const { data, error, loading, reload } = useLoad((s) => s.sources(), [], { refreshMs: 30_000 });
  const markets = useLoad((s) => s.listMarkets({}), [], { refreshMs: 60_000 });
  const records = new Map((data ?? []).map((r) => [r.host, r]));
  const uses = sitesFromMarkets(markets.data?.markets ?? []);
  // Sites with a record first, then by how many markets rely on them.
  const hosts = [...new Set([...records.keys(), ...uses.keys()])].sort((a, b) => {
    const ra = records.has(a) ? 1 : 0;
    const rb = records.has(b) ? 1 : 0;
    const na = (uses.get(a)?.settles.length ?? 0) + (uses.get(a)?.opens.length ?? 0);
    const nb = (uses.get(b)?.settles.length ?? 0) + (uses.get(b)?.opens.length ?? 0);
    return rb - ra || nb - na || a.localeCompare(b);
  });
  const ready = !!data || !!markets.data;
  return (
    <div className="wrap pb-8 pt-10">
      <PageHead icon={<Globe size={16} aria-hidden />} title="Web sources">
        Every site a market here reads, which markets rely on it, and what registered witnesses have seen there. The on-chain record is written only by witness-signed
        evidence: counts, not a rating, and it has no effect on how any market settles.
      </PageHead>

      <div className="mt-10">
        {error && !ready ? (
          <ErrorNote error={error} onRetry={reload} />
        ) : (loading || markets.loading) && !ready ? (
          <div className="grid gap-6 md:grid-cols-2">
            <Skeleton className="h-[220px]" />
            <Skeleton className="h-[220px]" />
          </div>
        ) : !hosts.length ? (
          <div className="card p-6 text-soft">No market on this cluster reads a web source yet.</div>
        ) : (
          <div className="grid gap-6 md:grid-cols-2">
            {hosts.map((host) => {
              const s = records.get(host);
              const u = uses.get(host);
              return (
                <article key={host} className="card p-5 sm:p-6">
                  <div className="flex items-start justify-between gap-3">
                    <h2 className="num min-w-0 break-all text-[19px]">{host}</h2>
                    {s && (
                      <span className="shrink-0 text-[13px]">
                        <ExplorerLink id={s.account}>record</ExplorerLink>
                      </span>
                    )}
                  </div>

                  <MarketList label="Settles these markets" markets={u?.settles ?? []} />
                  <MarketList label="Opening checks for these price markets (volume and price)" markets={u?.opens ?? []} />

                  {s ? (
                    <>
                      <div className="mt-5 grid grid-cols-3 gap-4 border-t border-line pt-5">
                        <Stat label="Settled YES" value={s.proofs} />
                        <Stat label="Disagreements" value={s.disagreements} sub="Claims challenged: f + 1 witnesses saw the opposite within the market's challenge window" />
                        <Stat label="Retractions" value={s.retractions} sub="Later fetches no longer showed a claim" />
                      </div>
                      <div className="mt-5">
                        <p className="label flex items-center gap-1.5">
                          <Eye size={14} aria-hidden /> Witness readings
                        </p>
                        <div className="mt-2">
                          <SourceReadingsBar s={s} />
                        </div>
                        <p className="num mt-2 flex flex-wrap gap-x-4 gap-y-1 text-[13px] text-soft">
                          <span style={{ color: "var(--yes)" }}>{s.sightings.holds} held</span>
                          <span style={{ color: "var(--no)" }}>{s.sightings.does_not_hold} did not hold</span>
                          <span style={{ color: "var(--p-accent)" }}>{s.sightings.malformed} unreadable</span>
                          <span className="text-muted">{s.sightings.fetch_failed} fetch failed</span>
                        </p>
                      </div>
                      <p className="mt-4 text-[13px] text-muted">
                        First seen at slot {s.first_seen_slot.toLocaleString("en-US")}, last at slot {s.last_seen_slot.toLocaleString("en-US")}.
                      </p>
                    </>
                  ) : (
                    <p className="mt-5 border-t border-line pt-4 text-[14px] leading-relaxed text-soft">
                      {u?.settles.length
                        ? "No signed readings on record yet. Witnesses post them when a market that reads this site reaches its result; the record starts then."
                        : "Price markets' opening checks read this site; those readings are kept with each market (its volume check and opening price), not in a site record."}
                    </p>
                  )}
                </article>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
