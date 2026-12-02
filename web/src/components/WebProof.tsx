import { CheckCircle, Code, FileMagnifyingGlass, Robot, SealCheck, ShieldWarning, Terminal, XCircle } from "@phosphor-icons/react";
import { ReactNode, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { useData, useLoad } from "../lib/data";
import { duration, relative, shortAddr, usd, utcDate } from "../lib/format";
import { ruleSymbolic, webRule } from "../lib/render";
import type { EvidenceView, MarketView, SightingView, WitnessView } from "../lib/types";
import { claimResults, SignatureCheck, verifySightings } from "../lib/webproof";
import { ExplorerLink, Hint } from "./bits";
import { CopyButton } from "./CodeBlock";

/** Seconds until a unix time, re-rendering every second. */
export function useClock(everyMs = 1000): number {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), everyMs);
    return () => clearInterval(t);
  }, [everyMs]);
  return now;
}

/** A countdown to a unix time ("4 min"), or `done` once it has passed. */
export function TsCountdown({ until, done = "now" }: { until: number; done?: string }) {
  const now = useClock();
  const left = until - now;
  if (left <= 0) return <span className="num">{done}</span>;
  return (
    <span className="num" title={utcDate(until)}>
      {left < 90 ? `${Math.ceil(left)} s` : duration(left)}
    </span>
  );
}

/** A one-line shell command with a copy button: what a keeper or anyone runs for the steps the app leaves to the CLI. */
export function CliCommand({ cmd }: { cmd: string }) {
  return (
    <div className="flex min-w-0 items-center gap-1 rounded-md border border-line pl-3" style={{ background: "#12100d" }}>
      <Terminal size={15} className="shrink-0 text-muted" aria-hidden />
      <code className="num min-w-0 flex-1 truncate py-2 text-[13px] text-soft" title={cmd}>
        {cmd}
      </code>
      <CopyButton text={cmd} label="command" />
    </div>
  );
}

/** "The rule in words", the deterministic listing of exactly what code checks, and the gateway's neutral AI description. */
export function RulesAsCode({ m }: { m: MarketView }) {
  const { kind } = useData();
  const symbolic = m.rule_symbolic ?? ruleSymbolic(m.rule_kind, m.rule, m.close_ts, m.created_ts);
  const note = useLoad((s) => s.explainer(m.address), [m.address], { refreshMs: 60_000 });
  const ex = note.data;
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="rules-code">
      <div className="flex items-center gap-2">
        <Code size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
        <h2 id="rules-code" className="text-[24px]">
          Rules as code
        </h2>
      </div>
      <p className="mt-3 text-[16px] leading-relaxed text-soft [overflow-wrap:anywhere]">{m.rule_text}</p>
      <div className="relative mt-4 min-w-0">
        <pre className="code text-[13px]" aria-label="The rule exactly as the program checks it">
          {symbolic}
        </pre>
        <CopyButton text={symbolic} label="rule listing" className="absolute right-1 top-1" />
      </div>
      <p className="mt-2 text-[13px] text-muted">
        Generated from the rule stored on chain, the same listing the CLI prints. The rule is hashed into the event id{" "}
        <span className="num break-all">{m.event_id.slice(0, 16)}…</span>, so it can never change.
      </p>
      {ex?.note ? (
        <div className="mt-5 rounded-md border border-line p-4" style={{ background: "color-mix(in oklab, var(--p-ink) 3%, var(--p-surface))" }}>
          <p className="flex flex-wrap items-center gap-2 text-[14px] font-medium text-soft">
            <Robot size={18} aria-hidden /> AI description
            <span className="text-[13px] font-normal text-muted">
              Written by {ex.note.model}
              {kind === "gateway" ? " on this gateway" : ""}. It explains the rule; it predicts nothing and decides nothing.
            </span>
          </p>
          {ex.stale && <p className="mt-2 text-[13px]" style={{ color: "var(--p-accent)" }}>Written for an older version of the description prompt.</p>}
          <p className="mt-3 text-[15px] leading-relaxed text-soft">{ex.note.description}</p>
          {ex.note.sources.length > 0 && (
            <ul className="mt-3 grid gap-1 text-[13px]">
              {ex.note.sources.map((s) => (
                <li key={s.url}>
                  <a className="link" href={s.url} target="_blank" rel="noreferrer">
                    {s.title || s.url}
                  </a>
                </li>
              ))}
            </ul>
          )}
        </div>
      ) : ex?.generating ? (
        <p className="mt-4 text-[14px] text-muted">The gateway is writing a plain-language description of this rule.</p>
      ) : null}
    </section>
  );
}

function witnessName(list: WitnessView[] | null, address: string): string | null {
  return list?.find((w) => w.address.toLowerCase() === address.toLowerCase())?.name ?? null;
}

function SightingTable({ rows, witnesses, checks, label }: { rows: SightingView[]; witnesses: WitnessView[] | null; checks: SignatureCheck[] | null; label: string }) {
  return (
    <div className="mt-3 overflow-x-auto">
      <table className="w-full min-w-[560px] text-left text-[14px]" aria-label={label}>
        <thead>
          <tr className="text-[13px] text-muted">
            <th className="pb-2 font-medium">Witness</th>
            <th className="pb-2 font-medium">Reading</th>
            <th className="pb-2 font-medium">Fetched</th>
            <th className="pb-2 font-medium">
              Page hash
              <Hint>SHA-256 of the response body the witness fetched. Two witnesses reading the same bytes report the same hash.</Hint>
            </th>
            <th className="pb-2 text-right font-medium">Signature</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((s, i) => {
            const c = checks?.[i];
            const name = witnessName(witnesses, s.witness);
            return (
              <tr key={`${s.witness}-${s.fetched_at}`} className="border-t border-line align-top">
                <td className="py-2.5 pr-3">
                  <span className="block">{name ?? "Unlisted name"}</span>
                  <span className="num text-[12px] text-muted" title={s.witness}>
                    {s.witness.slice(0, 8)}…{s.witness.slice(-4)}
                  </span>
                </td>
                <td className="num py-2.5 pr-3">
                  <span className="break-all">{s.extracted || "–"}</span>
                  <span className="block text-[12px] text-muted">HTTP {s.http_status}</span>
                </td>
                <td className="py-2.5 pr-3 text-[13px]">
                  <span className="block">{utcDate(s.fetched_at)}</span>
                  <span className="text-muted">{relative(s.fetched_at)}</span>
                </td>
                <td className="num py-2.5 pr-3 text-[12px] text-soft" title={s.content_sha256}>
                  {s.content_sha256.slice(0, 12)}…
                </td>
                <td className="py-2.5 text-right">
                  {!c ? (
                    <span className="text-[13px] text-muted">not checked</span>
                  ) : c.ok && c.listed ? (
                    <span className="inline-flex items-center gap-1 text-[13px]" style={{ color: "var(--yes)" }} title={`digest ${c.digest}`}>
                      <CheckCircle size={16} weight="fill" aria-hidden /> signed
                    </span>
                  ) : (
                    <span className="inline-flex items-center gap-1 text-[13px]" style={{ color: "var(--no)" }} title={c.recovered ? `recovers to ${c.recovered}` : "does not recover"}>
                      <XCircle size={16} weight="fill" aria-hidden /> {c.ok ? "not listed" : "mismatch"}
                    </span>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function Fact({ k, children }: { k: string; children: ReactNode }) {
  return (
    <div>
      <dt className="label">{k}</dt>
      <dd className="m-0 mt-1 text-[15px]">{children}</dd>
    </div>
  );
}

/** Where the evidence stands now, in one line, with what (and when) comes next. */
function phase(m: MarketView, e: EvidenceView, slot: number, now: number): { title: string; body: ReactNode; cmd?: string } {
  const claim = e.claim_outcome.toUpperCase();
  if (m.status === "settled") {
    const stood = m.outcome === e.claim_outcome;
    return {
      title: stood ? `The claim stood: ${claim}` : `Settled ${m.outcome.toUpperCase()}`,
      body: e.challenged
        ? stood
          ? "Fresh readings agreed with the claim, so the challenger's bond went to the claimant."
          : "The source contradicted itself during the re-check, so nothing could be decided: both bonds were returned."
        : "Nobody challenged the evidence in its window.",
    };
  }
  if (e.challenged) {
    const running = now < e.recheck_end_ts;
    return {
      title: running ? "Challenged: re-check running" : "Re-check over",
      body: running ? (
        <>
          Fresh readings fetched after the challenge decide it. The re-check ends in <TsCountdown until={e.recheck_end_ts} />. If only the claim side is shown again, {claim} stands;
          otherwise the market settles INVALID.
        </>
      ) : (
        "Anyone can settle the market now."
      ),
      cmd: running ? `predicant recheck ${m.address}` : `predicant settle ${m.address}`,
    };
  }
  const end = m.observation?.challenge_end_slot ?? 0;
  if (slot && slot < end) {
    return {
      title: `${claim} claimed: challenge window open`,
      body: (
        <>
          For about <TsCountdown until={now + ((end - slot) * 400) / 1000} />, {webRule(m.rule).challenge_threshold} of the listed witnesses can contradict it with readings from the same
          minute, locking a matching bond.
        </>
      ),
      cmd: `predicant challenge ${m.address}`,
    };
  }
  return { title: `${claim} claimed: window closed`, body: "Nobody challenged it in time. Anyone can settle the market now.", cmd: `predicant settle ${m.address}` };
}

/** The evidence a web-proof market was (or is being) settled on, and an in-browser check of every signature. */
export function EvidencePanel({ m, slot }: { m: MarketView; slot: number }) {
  const { read } = useData();
  const now = useClock();
  const e = m.evidence;
  const witnesses = useLoad((s) => s.witnesses(), [], { refreshMs: 120_000 });
  const [checks, setChecks] = useState<{ claim: SignatureCheck[]; challenge: SignatureCheck[] } | null>(null);
  const [verifying, setVerifying] = useState(false);
  const [verifyError, setVerifyError] = useState<string | null>(null);
  const rule = webRule(m.rule);
  const key = e ? `${e.posted_slot}-${e.challenged_ts}` : "";
  useEffect(() => setChecks(null), [key]);

  const verified = useMemo(() => {
    if (!checks) return null;
    const all = [...checks.claim, ...checks.challenge];
    return { ok: all.filter((c) => c.ok && c.listed).length, total: all.length };
  }, [checks]);

  if (!e) {
    const closed = m.close_ts <= now;
    const grace = m.close_ts + rule.grace_secs;
    return (
      <section className="card p-5 sm:p-6" aria-labelledby="evidence">
        <div className="flex items-center gap-2">
          <FileMagnifyingGlass size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
          <h2 id="evidence" className="text-[24px]">
            Evidence
          </h2>
        </div>
        <p className="mt-3 text-soft">
          {rule.mode === "final_result"
            ? `No evidence yet. Once ${rule.host} publishes the final record, any keeper can collect ${rule.threshold} of ${rule.witnesses.length} witness signatures and post them; the first evidence stops trading.`
            : closed
              ? `No evidence yet. NO evidence can be posted from ${utcDate(m.close_ts + rule.max_age_secs)}; YES evidence must have been fetched before close.`
              : `No evidence yet. YES evidence is a signed reading fetched before close showing the check holds.`}{" "}
          {now > grace ? "The grace period is over, so the market can be settled INVALID." : closed ? <>Evidence can be posted for <TsCountdown until={grace} /> more.</> : null}
        </p>
        <div className="mt-4">
          <CliCommand cmd={`predicant prove ${m.address}`} />
        </div>
      </section>
    );
  }

  const { claim: claimResult, challenge: challengeResult } = claimResults(e);
  const p = phase(m, e, slot, now);

  async function verify() {
    setVerifying(true);
    setVerifyError(null);
    try {
      // Signatures come from the record on chain (the gateway's view leaves them out).
      const full = await read((s) => s.evidence(m));
      if (!full) throw new Error("No evidence record was found on chain for this market.");
      setChecks({ claim: verifySightings(rule, full.sightings, claimResult), challenge: verifySightings(rule, full.challenge_sightings, challengeResult) });
    } catch (err) {
      setVerifyError(err instanceof Error ? err.message : String(err));
    } finally {
      setVerifying(false);
    }
  }

  const owedLine =
    m.status === "settled" && (e.owed_claimant > 0 || e.owed_challenger > 0)
      ? `Still to collect: ${e.owed_claimant > 0 ? `${usd(e.owed_claimant)} USDC to the claimant` : ""}${e.owed_claimant > 0 && e.owed_challenger > 0 ? ", " : ""}${
          e.owed_challenger > 0 ? `${usd(e.owed_challenger)} USDC to the challenger` : ""
        }.`
      : null;

  return (
    <section className="card p-5 sm:p-6" aria-labelledby="evidence">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <FileMagnifyingGlass size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
          <h2 id="evidence" className="text-[24px]">
            Evidence
          </h2>
        </div>
        <span className="rounded-sm px-2 py-1 text-[13px] font-medium" style={{ color: e.claim_outcome === "yes" ? "var(--yes)" : "var(--no)", background: "rgb(255 255 255 / .06)" }}>
          Claims {e.claim_outcome.toUpperCase()}: the check {e.claim === "holds" ? "holds" : "does not hold"}
        </span>
      </div>

      <div className="mt-4 rounded-md border border-line p-4">
        <p className="text-[17px]">{p.title}</p>
        <p className="mt-1 text-[15px] text-soft">{p.body}</p>
        {owedLine && <p className="mt-1 text-[15px] text-soft">{owedLine}</p>}
        {p.cmd && (
          <div className="mt-3">
            <CliCommand cmd={p.cmd} />
            <p className="mt-1.5 text-[13px] text-muted">Challenges and re-checks need witness signatures, so keepers and the CLI post them; this page shows where they stand.</p>
          </div>
        )}
      </div>

      <dl className="mt-5 grid grid-cols-2 gap-4 sm:grid-cols-4">
        <Fact k="Posted by">
          <ExplorerLink id={e.posted_by} />
        </Fact>
        <Fact k="Posted">{relative(e.posted_ts)}</Fact>
        <Fact k="Claim bond">
          <span className="num">{usd(e.claim_bond)} USDC</span>
        </Fact>
        <Fact k="Signatures needed">
          <span className="num">
            {rule.threshold} of {rule.witnesses.length}
          </span>
        </Fact>
      </dl>

      <h3 className="mt-6 text-[18px]">Each witness's reading</h3>
      <SightingTable rows={e.sightings} witnesses={witnesses.data} checks={checks?.claim ?? null} label="Claim readings" />

      {e.challenged && (
        <div className="mt-6 border-t border-line pt-5">
          <h3 className="flex items-center gap-2 text-[18px]">
            <ShieldWarning size={20} style={{ color: "var(--p-accent)" }} aria-hidden /> Challenge
          </h3>
          <dl className="mt-3 grid grid-cols-2 gap-4 sm:grid-cols-4">
            <Fact k="Challenger">{e.challenger ? <ExplorerLink id={e.challenger} /> : "–"}</Fact>
            <Fact k="Challenge bond">
              <span className="num">{usd(e.challenge_bond)} USDC</span>
            </Fact>
            <Fact k="Re-check">{now < e.recheck_end_ts ? <>ends in <TsCountdown until={e.recheck_end_ts} /></> : `ended ${relative(e.recheck_end_ts)}`}</Fact>
            <Fact k="Fresh readings">
              <span className="block text-[14px]">Claim side: {e.recheck_claim ? "shown" : "not yet"}</span>
              <span className="block text-[14px]">Challenge side: {e.recheck_challenge ? "shown" : "not yet"}</span>
            </Fact>
          </dl>
          <SightingTable rows={e.challenge_sightings} witnesses={witnesses.data} checks={checks?.challenge ?? null} label="Challenge readings" />
        </div>
      )}

      <div className="mt-6 flex flex-wrap items-center gap-3 border-t border-line pt-5">
        <button type="button" className="btn btn--secondary" onClick={verify} disabled={verifying}>
          <SealCheck size={18} aria-hidden /> {verifying ? "Checking…" : checks ? "Verify again" : "Verify signatures"}
        </button>
        {verified && (
          <span className="text-[15px]" style={{ color: verified.ok === verified.total ? "var(--yes)" : "var(--no)" }}>
            {verified.ok} of {verified.total} signature{verified.total === 1 ? "" : "s"} recover to a listed witness
          </span>
        )}
        {verifyError && (
          <span className="text-[15px]" style={{ color: "var(--no)" }}>
            {verifyError}
          </span>
        )}
      </div>
      <p className="mt-2 text-[13px] leading-relaxed text-muted">
        Your browser rebuilds each statement from the market's rule and the witness's reading, hashes it as keccak256("predicant-witness-statement-v2" ‖ borsh(statement)) and
        recovers the secp256k1 key that signed it. No server is trusted: the signatures are read from the evidence account on Solana.{" "}
        <ExplorerLink id={m.address}>Market account</ExplorerLink>
      </p>
    </section>
  );
}

/** Stake in SOL. */
export function sol(lamports: number): string {
  return (lamports / 1e9).toLocaleString("en-US", { maximumFractionDigits: 2 });
}

export function WitnessLink({ address, witnesses }: { address: string; witnesses: WitnessView[] | null }) {
  const name = witnessName(witnesses, address);
  return (
    <Link to="/witnesses" className="link num text-[13px]" title={address}>
      {name ? `${name} · ` : ""}
      {shortAddr(address)}
    </Link>
  );
}
