/**
 * The devnet faucet (GET /v1/faucet/log): what it handed out in the last day or week, its wallet's SOL
 * and runway, then every claim, newest first (time, wallet, pUSDC, SOL, transaction), filterable by
 * whose wallets they were, and the refused claims as counts. No IP address or anything else about the
 * person asking is kept; the wallet is public on chain.
 */
import { useEffect, useState } from "react";
import { Seg } from "../../pages/Markets";
import { ExplorerLink, Skeleton, Stat } from "../bits";
import { FaucetLog, FaucetTotals, normalizeFaucetLog, OursFilter, REASON_WORDS, REASONS } from "../../lib/faucetlog";
import { HealthDetail, short } from "../../lib/health";
import { clock, CountBars, dayClock, LevelIcon, n, NotReported, Ok, Panel, Stats, Table, td } from "./parts";
import { runwayWords, sol } from "./Wallets";

type Range = "24h" | "7d";
const RANGES: Array<[Range, string]> = [
  ["24h", "24 hours"],
  ["7d", "7 days"],
];
const WHOSE: Array<[OursFilter, string]> = [
  ["", "All"],
  ["false", "Outside users"],
  ["true", "Ours"],
];
const EMPTY: Record<OursFilter, string> = {
  "": "No faucet claims in the last 30 days.",
  false: "No claims from outside users in the last 30 days.",
  true: "None of our own wallets claimed in the last 30 days.",
};

const usdc = (base: number) => (base / 1e6).toLocaleString("en-US", { maximumFractionDigits: 2 });
const solOf = (lamports: number) => (lamports / 1e9).toLocaleString("en-US", { maximumFractionDigits: 3 });
const when = (ts: number, now: number) => (new Date(ts * 1000).toDateString() === new Date(now * 1000).toDateString() ? clock(ts) : dayClock(ts));
const plural = (k: number, one: string, many = `${one}s`) => `${n(k)} ${k === 1 ? one : many}`;
/** Rows shown before "Show all". */
const FIRST_ROWS = 25;

function Totals({ log }: { log: FaucetLog }) {
  const [range, setRange] = useState<Range>("24h");
  const t: FaucetTotals = log.totals[range];
  const span = range === "24h" ? "in the last day" : "in the last week";
  const w = log.wallet;
  const rw = w ? runwayWords(w) : null;
  const share = t.ours_share;
  return (
    <Panel
      id="h-faucet"
      title="Faucet"
      note="What the devnet faucet handed out: 100 pUSDC a claim, and a wallet's first claim also brings a little SOL. Our own wallets are the demo, bot and test keys this deployment knows."
      aside={<Seg value={range} options={RANGES} onChange={setRange} label="Totals over" />}
    >
      {log.issues.length > 0 && (
        <ul className="mb-5 grid gap-2" aria-label="Faucet problems">
          {log.issues.map((i) => (
            <li key={i.kind} className="flex gap-2.5 text-[15px] leading-relaxed">
              <LevelIcon level={i.level} />
              <span>{i.text}</span>
            </li>
          ))}
        </ul>
      )}
      <Stats>
        <Stat label="Claims" value={n(t.claims)} sub={`${plural(t.claims_with_sol, "with SOL", "with SOL")} for a new wallet`} />
        <Stat label="Wallets" value={n(t.wallets)} sub={t.ours.wallets ? `${plural(t.ours.wallets, "of ours", "of ours")}` : "none of ours"} />
        <Stat label="pUSDC handed out" value={usdc(t.pusdc)} sub={share != null ? `${Math.round(share * 100)}% to our own wallets` : span} />
        <Stat label="SOL handed out" value={solOf(t.sol_lamports)} sub={t.ours.sol_lamports ? `${solOf(t.ours.sol_lamports)} to our own wallets` : span} />
      </Stats>
      <div className="hair mt-6 grid gap-6 pt-5 md:grid-cols-2 [&>*]:min-w-0">
        <div>
          <h4 className="label mb-2">Faucet wallet</h4>
          {!w ? (
            <NotReported>This gateway has no faucet.</NotReported>
          ) : (
            <>
              <p className="flex flex-wrap items-baseline gap-x-3 text-[15px]">
                <span className={`num text-[17px] ${w.sol != null && w.sol < w.low_sol ? "text-no" : ""}`}>{w.sol == null ? "–" : sol(w.sol)}</span>
                <ExplorerLink id={w.address}>
                  <span className="num text-[13px] text-muted">{short(w.address)}</span>
                </ExplorerLink>
              </p>
              {rw?.text && <p className={`mt-1 text-[14px] ${rw.tone === "bad" ? "text-no" : rw.tone === "warn" ? "text-accent" : rw.tone === "quiet" ? "text-muted" : "text-soft"}`}>{rw.text}</p>}
              <p className="mt-1 text-[13px] text-muted">Warns under {sol(w.low_sol)}.</p>
            </>
          )}
        </div>
        <div>
          <h4 className="label mb-2">Refused claims</h4>
          <CountBars
            rows={REASONS.map((r) => [REASON_WORDS[r], t.refused[r]])}
            empty={`No claims refused ${span}.`}
            label={`Refused claims by reason, ${span}`}
          />
          {t.refused_total > 0 && <p className="mt-2 text-[13px] text-muted">Claims over the per-address limit aren&apos;t recorded.</p>}
        </div>
      </div>
    </Panel>
  );
}

function Claims({ log, ours, setOurs }: { log: FaucetLog | null; ours: OursFilter; setOurs: (o: OursFilter) => void }) {
  const [all, setAll] = useState(false);
  const refused = log?.refusals ?? [];
  const refusedTotal = refused.reduce((a, r) => a + r.count, 0);
  return (
    <Panel
      id="h-faucet-claims"
      title="Claims"
      note={
        log && !log.stored
          ? `Newest first, since this gateway started (${dayClock(log.covers_from)}): it keeps no database to read older claims from. Times are in your time zone.`
          : "Newest first, from the last 30 days. Times are in your time zone."
      }
      aside={<Seg value={ours} options={WHOSE} onChange={setOurs} label="Whose wallets" />}
    >
      {!log ? (
        <Skeleton className="h-[240px]" />
      ) : log.claims.length === 0 ? (
        <Ok>{EMPTY[ours]}</Ok>
      ) : (
        <>
          <Table caption="Faucet claims, newest first" head={["Time", "Wallet", "pUSDC", "SOL", "Transaction"]} left={[0, 1, 4]} min={600}>
            {(all ? log.claims : log.claims.slice(0, FIRST_ROWS)).map((c, i) => {
              const sig = c.signatures[0];
              return (
                <tr key={`${c.ts}:${c.wallet}:${i}`} className="border-t border-line">
                  <td className="num whitespace-nowrap py-2.5 pr-4 text-left align-top text-soft">{when(c.ts, log.now)}</td>
                  <th scope="row" className="py-2.5 pr-4 text-left align-top font-normal">
                    <span className="inline-flex flex-wrap items-center gap-2">
                      <ExplorerLink id={c.wallet}>
                        <span className="num">{short(c.wallet)}</span>
                      </ExplorerLink>
                      {c.ours && (
                        <span className="rounded-full border border-line px-2 py-px text-[12px] text-muted" title="One of this deployment's demo, bot or test wallets">
                          Ours
                        </span>
                      )}
                    </span>
                  </th>
                  <td className={td}>{usdc(c.pusdc)}</td>
                  <td className={`${td} ${c.sol_lamports ? "" : "text-muted"}`}>{c.sol_lamports ? solOf(c.sol_lamports) : "–"}</td>
                  <td className="py-2.5 text-left align-top">
                    {sig ? (
                      <ExplorerLink id={sig} kind="tx">
                        <span className="num">{short(sig)}</span>
                      </ExplorerLink>
                    ) : (
                      <span className="text-muted">–</span>
                    )}
                  </td>
                </tr>
              );
            })}
          </Table>
          {!all && log.claims.length > FIRST_ROWS ? (
            <button type="button" className="btn btn--secondary btn--sm mt-4" onClick={() => setAll(true)}>
              Show all {n(log.claims.length)} claims
            </button>
          ) : (
            log.more && <p className="mt-3 text-[13px] text-muted">Showing the newest {n(log.claims.length)}.</p>
          )}
        </>
      )}
      {log && refusedTotal > 0 && (
        <details className="mt-5 border-t border-line pt-3">
          <summary className="cursor-pointer text-[14px] text-muted">
            {plural(refusedTotal, "refused claim")} in the same time, by minute
          </summary>
          <ul className="mt-2 grid text-[14px]" aria-label="Refused claims, newest first">
            {refused.map((r) => (
              <li key={`${r.ts}:${r.reason}`} className="grid grid-cols-[auto_minmax(0,1fr)_auto] gap-x-3 border-t border-line py-2 first:border-t-0">
                <span className="num text-muted">{when(r.ts, log.now)}</span>
                <span className={r.reason === "faucet_empty" ? "text-no" : "text-soft"}>{REASON_WORDS[r.reason]}</span>
                <span className="num">{n(r.count)}</span>
              </li>
            ))}
          </ul>
        </details>
      )}
    </Panel>
  );
}

export function FaucetSection({ h, loadLog }: { h: HealthDetail; loadLog: ((ours: OursFilter) => Promise<unknown>) | null }) {
  const [ours, setOurs] = useState<OursFilter>("");
  const [state, setState] = useState<{ key: OursFilter; log: FaucetLog | null; error: boolean } | null>(null);
  // Reloaded with each refresh of the page's report (h.now); what's on screen stays until the new answer arrives.
  useEffect(() => {
    if (!loadLog) return;
    let alive = true;
    loadLog(ours).then(
      (raw) => alive && setState({ key: ours, log: normalizeFaucetLog(raw), error: false }),
      () => alive && setState((s) => (s?.key === ours && s.log ? s : { key: ours, log: null, error: true })),
    );
    return () => {
      alive = false;
    };
  }, [loadLog, ours, h.now]);

  if (!loadLog || (state?.error && !state.log)) {
    return (
      <Panel id="h-faucet" title="Faucet">
        <NotReported>This gateway doesn&apos;t keep a faucet log yet.</NotReported>
      </Panel>
    );
  }
  // Totals don't depend on the filter: keep the last answer's while a new filter loads.
  const shown = state?.key === ours ? state.log : null;
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      {state?.log ? <Totals log={state.log} /> : <Skeleton className="h-[320px]" />}
      <Claims log={shown} ours={ours} setOurs={setOurs} />
    </div>
  );
}
