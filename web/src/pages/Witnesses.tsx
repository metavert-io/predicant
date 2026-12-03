import { Eye, Globe, UsersThree } from "@phosphor-icons/react";
import { ReactNode } from "react";
import { Link } from "react-router";
import { ErrorNote, ExplorerLink, Hint, Skeleton, Stat } from "../components/bits";
import { CopyButton } from "../components/CodeBlock";
import { CliCommand, sol, SourceReadingsBar } from "../components/WebProof";
import { useLoad, useSlot } from "../lib/data";
import { duration, slotsToSeconds } from "../lib/format";
import { headline } from "../lib/render";
import type { MarketView, WitnessView } from "../lib/types";

function PageHead({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return (
    <header className="enter max-w-[820px]">
      <p className="label flex items-center gap-2">{icon} Web proofs</p>
      <h1 className="mt-3 text-[40px] leading-[1.05] sm:text-[56px]">{title}</h1>
      <div className="mt-4 text-[18px] leading-relaxed text-soft">{children}</div>
    </header>
  );
}

function WitnessStatus({ w, slot }: { w: WitnessView; slot: number }) {
  if (w.slashed)
    return (
      <span className="text-[14px] font-medium" style={{ color: "var(--no)" }}>
        Slashed
      </span>
    );
  if (w.unbond_at_slot > 0) {
    const left = w.unbond_at_slot - slot;
    return (
      <span className="text-[14px] font-medium" style={{ color: "var(--p-accent)" }} title={`Unlocks at slot ${w.unbond_at_slot.toLocaleString("en-US")}`}>
        Unbonding{left > 0 && slot ? `, about ${duration(slotsToSeconds(left))} left` : ""}
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1.5 text-[14px] font-medium" style={{ color: "var(--yes)" }}>
      <span className="h-1.5 w-1.5 rounded-full" style={{ background: "var(--yes)" }} aria-hidden /> Active
    </span>
  );
}

export function WitnessesPage() {
  const { data, error, loading, reload } = useLoad((s) => s.witnesses(), [], { refreshMs: 30_000 });
  const slot = useSlot(5000);
  const list = data ?? [];
  const active = list.filter((w) => w.active);
  const staked = list.reduce((a, w) => a + w.stake, 0);
  return (
    <div className="wrap pb-8 pt-10">
      <PageHead icon={<UsersThree size={16} aria-hidden />} title="Witness registry">
        A witness is a key that fetches a public page, applies a market's check and signs what it saw. Anyone can run one. Each market lists the witnesses it trusts when it is
        created and declares how many may be faulty: n witnesses tolerate f with n ≥ 3f + 1, a claim needs n − f signatures, and f + 1 opposite readings in its challenge window
        make it INVALID. A witness caught signing two different answers about the same fetch loses its whole stake: half to whoever reported it, half burned.
      </PageHead>

      <section className="mt-10 grid grid-cols-2 gap-5 border-y border-line py-6 sm:grid-cols-4" aria-label="Totals">
        <Stat label="Registered" value={data ? list.length : "…"} />
        <Stat label="Can be listed now" value={data ? active.length : "…"} sub="Not slashed, not unbonding" />
        <Stat label="Staked" value={data ? `${sol(staked)} SOL` : "…"} sub="Locked while markets need them" />
        <Stat label="Signed proofs" value={data ? list.reduce((a, w) => a + w.attestations, 0).toLocaleString("en-US") : "…"} sub="Readings that counted as evidence" />
      </section>

      <section className="mt-8" aria-labelledby="registry">
        <h2 id="registry" className="text-[28px]">
          Every registered witness
        </h2>
        <div className="mt-4">
          {error && !data ? (
            <ErrorNote error={error} onRetry={reload} />
          ) : loading && !data ? (
            <Skeleton className="h-[260px]" />
          ) : !list.length ? (
            <div className="card p-6 text-soft">No witness is registered on this cluster yet.</div>
          ) : (
            <div className="card overflow-x-auto p-2 sm:p-4">
              <table className="w-full min-w-[860px] text-left text-[15px]">
                <thead>
                  <tr className="text-[13px] text-muted">
                    <th className="px-3 pb-2 font-medium">Witness</th>
                    <th className="px-3 pb-2 font-medium">Address</th>
                    <th className="px-3 pb-2 text-right font-medium">Stake</th>
                    <th className="px-3 pb-2 text-right font-medium">
                      Proofs
                      <Hint>Signed readings that counted as evidence for a market's claim or challenge.</Hint>
                    </th>
                    <th className="px-3 pb-2 text-right font-medium">
                      Horizon
                      <Hint>How far ahead its operator lets a new market tie up its stake. Markets that would need it longer can't list it.</Hint>
                    </th>
                    <th className="px-3 pb-2 font-medium">Status</th>
                  </tr>
                </thead>
                <tbody>
                  {list.map((w) => (
                    <tr key={w.address} className="border-t border-line align-top">
                      <td className="px-3 py-3">
                        <span className="block">{w.name || "Unnamed"}</span>
                        <a className="link text-[13px] text-muted" href={w.endpoint} target="_blank" rel="noreferrer">
                          {w.endpoint.replace(/^https:\/\//, "")}
                        </a>
                      </td>
                      <td className="px-3 py-3">
                        <span className="flex items-center">
                          <span className="num text-[13px]" title={w.address}>
                            {w.address.slice(0, 10)}…{w.address.slice(-6)}
                          </span>
                          <CopyButton text={w.address} label={`${w.name} address`} />
                        </span>
                        <span className="text-[13px]">
                          <ExplorerLink id={w.account}>account</ExplorerLink>
                        </span>
                      </td>
                      <td className="num px-3 py-3 text-right">{sol(w.stake)} SOL</td>
                      <td className="num px-3 py-3 text-right">{w.attestations.toLocaleString("en-US")}</td>
                      <td className="num px-3 py-3 text-right">{w.max_obligation_secs ? `${Math.round(w.max_obligation_secs / 86_400)} days` : "–"}</td>
                      <td className="px-3 py-3">
                        <WitnessStatus w={w} slot={slot} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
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
              {headline(m)}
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
                        <Stat label="Disagreements" value={s.disagreements} sub="Claims challenged: f + 1 witnesses saw the opposite within a minute" />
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
