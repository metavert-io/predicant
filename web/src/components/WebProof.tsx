import { CheckCircle, Code, FileMagnifyingGlass, Globe, Robot, SealCheck, ShieldWarning, Terminal, UsersThree, Warning, XCircle } from "@phosphor-icons/react";
import { ReactNode, useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { useData, useLoad } from "../lib/data";
import { duration, relative, shortAddr, slotsToSeconds, usd } from "../lib/format";
import { Rel, useTimes, When } from "../lib/timezone";
import { ruleSymbolic, webRule } from "../lib/render";
import { invalidPaysWords, settledInvalidWords } from "../lib/invalid";
import type { EvidenceView, MarketView, SightingView, SourceEvidenceView, SourceView, WebSourceView, WitnessView } from "../lib/types";
import { config } from "../lib/config";
import { MAX_EXTRACTED_BYTES, STATEMENT_VERSION } from "../lib/eventspec";
import {
  agreementLine,
  claimResults,
  evidenceBySource,
  evidenceComplete,
  faultTolerance,
  ruleSources,
  settleExamples,
  SignatureCheck,
  sourcesNeeded,
  urlHost,
  verifySightings,
  challengeWhen,
  WITNESS_PAY_WINDOW_SECS,
} from "../lib/webproof";
import { ExplorerLink, Hint } from "./bits";
import { CopyButton } from "./CodeBlock";
import { CASH } from "../lib/cash";
import { EXPLAINER_LABEL, explainerLinks } from "../lib/explainer";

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
  const times = useTimes();
  const left = until - now;
  if (left <= 0) return <span className="num">{done}</span>;
  return (
    <span className="num" title={times.abs(until)}>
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
  const links = ex?.note ? explainerLinks(m, ex.note.sources) : [];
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
            <Robot size={18} aria-hidden /> {EXPLAINER_LABEL}
            <span className="text-[13px] font-normal text-muted">
              Written by {ex.note.model}
              {kind === "gateway" ? " on this gateway" : ""} from text the market's creator chose. It predicts nothing and has no say in the outcome.
            </span>
          </p>
          {ex.stale && <p className="mt-2 text-[13px]" style={{ color: "var(--p-accent)" }}>Written for an older version of the description prompt.</p>}
          <p className="mt-3 text-[15px] leading-relaxed text-soft">{ex.note.description}</p>
          {links.length > 0 && (
            <ul className="mt-3 grid gap-1 text-[13px]">
              {links.map((s) => (
                <li key={s.url}>
                  <a className="link" href={s.url} target="_blank" rel="noopener noreferrer">
                    {s.title || s.url}
                  </a>{" "}
                  <span className="text-muted">({s.host})</span>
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
                  <span className="block"><When ts={s.fetched_at} /></span>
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

const OUTCOME_COLOR = { yes: "var(--yes)", no: "var(--no)", invalid: "var(--p-accent)", waiting: "var(--p-muted)" } as const;

/** What the evidence settles the market as: the claim, INVALID once f + 1 witnesses challenged it, or "waiting" until enough sources showed it. */
export function settlesAs(e: EvidenceView): "yes" | "no" | "invalid" | "waiting" {
  if (e.challenged) return "invalid";
  if (!evidenceComplete(e)) return "waiting";
  const s = e.settles;
  return s === "yes" || s === "no" || s === "invalid" ? s : e.claim_outcome;
}

/** "statsapi.mlb.com and site.api.espn.com", "a, b and c". */
function andList(items: string[]): string {
  return items.length <= 2 ? items.join(" and ") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}

/** Where the evidence stands now, in one line, with what (and when) comes next. */
function phase(m: MarketView, e: EvidenceView, slot: number, now: number): { title: string; body: ReactNode; cmd?: string } {
  const claim = e.claim_outcome.toUpperCase();
  const r = webRule(m.rule);
  const count = ruleSources(r).length;
  const need = sourcesNeeded(r);
  const shown = evidenceBySource(e).length;
  const complete = evidenceComplete(e);
  const challengedOn = e.challenge_source != null && count > 1 ? ` on source ${e.challenge_source + 1}` : "";
  if (m.status === "settled") {
    return {
      title: e.challenged ? "Settled INVALID after a challenge" : !complete ? "Settled INVALID: too few sources" : `Settled ${m.outcome.toUpperCase()}`,
      body: e.challenged
        ? `${e.challenge_sightings.length} listed witnesses signed the opposite reading${challengedOn} ${challengeWhen(r.mode)}, so at least one honest witness disagreed. Nothing was forfeited.`
        : !complete
          ? `Only ${shown} of the ${need} sources needed showed the claim before the evidence deadline, so nobody showed the outcome: ${settledInvalidWords(m)}.`
          : "No f + 1 listed witnesses contradicted the claim in its window.",
    };
  }
  const end = m.observation?.challenge_end_slot ?? 0;
  const open = complete && slot > 0 && slot < end;
  if (e.challenged) {
    return {
      title: "Challenged: settles INVALID",
      body: open ? (
        <>
          {e.challenge_sightings.length} listed witnesses signed the opposite{challengedOn} {challengeWhen(r.mode)}. Anyone can settle once the window ends in{" "}
          <TsCountdown until={now + slotsToSeconds(end - slot)} />; it then settles INVALID: {invalidPaysWords(m)}.
        </>
      ) : (
        `${e.challenge_sightings.length} listed witnesses signed the opposite${challengedOn} ${challengeWhen(r.mode)}. Anyone can settle now as INVALID: ${invalidPaysWords(m)}.`
      ),
      cmd: open ? undefined : `predicant settle ${m.address}`,
    };
  }
  if (!complete) {
    const deadline = m.close_ts + r.grace_secs;
    const late = now > deadline;
    return {
      title: `${claim} shown on ${shown} of ${need} sources needed`,
      body: late ? (
        <>Too few sources showed the claim before the evidence deadline (<When ts={deadline} />). Anyone can settle the market INVALID now: {invalidPaysWords(m)}.</>
      ) : (
        <>
          Trading has stopped. The challenge window starts once {need} sources have each shown {claim}; readings from the others can be posted for{" "}
          <TsCountdown until={deadline} /> more. If too few sources show it by then, the market settles INVALID. A challenge with f + 1 = {r.challenge_threshold} opposite
          readings on any listed source voids it at once.
        </>
      ),
      cmd: late ? `predicant settle ${m.address}` : `predicant prove ${m.address}`,
    };
  }
  if (open) {
    return {
      title: `${claim} claimed: challenge window open`,
      body: (
        <>
          {count > 1 && <>{need === count ? `All ${count}` : `${shown} of ${count}`} sources have shown it. </>}
          For about <TsCountdown until={now + slotsToSeconds(end - slot)} />, {r.challenge_threshold} listed witness{r.challenge_threshold === 1 ? "" : "es"} who saw{" "}
          {r.mode === "before_deadline" ? "the check hold" : "the opposite"}
          {count > 1 ? " on any listed source" : ""} {challengeWhen(r.mode)} can challenge it. A challenge makes the market settle INVALID.
        </>
      ),
      cmd: `predicant challenge ${m.address}`,
    };
  }
  return { title: `${claim} claimed: window closed`, body: "No challenge arrived in time. Anyone can settle the market now.", cmd: `predicant settle ${m.address}` };
}

/** The readings of one result a source's on-chain record has counted, as a thin bar. */
export function SourceReadingsBar({ s }: { s: WebSourceView }) {
  const parts: Array<[number, string, string]> = [
    [s.sightings.holds, "var(--yes)", "check held"],
    [s.sightings.does_not_hold, "var(--no)", "did not hold"],
    [s.sightings.malformed, "var(--p-accent)", "unreadable"],
    [s.sightings.fetch_failed, "var(--p-muted)", "fetch failed"],
  ];
  const total = parts.reduce((a, [n]) => a + n, 0);
  if (!total) return null;
  return (
    <div className="flex h-1.5 w-full overflow-hidden rounded-full" role="img" aria-label={parts.map(([n, , l]) => `${n} ${l}`).join(", ")}>
      {parts.map(([n, c, l]) => (n ? <div key={l} style={{ width: `${(n / total) * 100}%`, background: c }} /> : null))}
    </div>
  );
}

/** A listed source's lowercase host, as its on-chain record (WebSource, seeded by sha256(host)) is keyed. */
const recordHost = (src: SourceView) => urlHost(src.url) ?? src.host.toLowerCase();

/** Where one source stands in the posted evidence. */
function sourceState(e: EvidenceView | null | undefined, index: number): { posted: SourceEvidenceView | null; challenged: boolean } {
  if (!e) return { posted: null, challenged: false };
  return { posted: evidenceBySource(e).find((g) => g.source === index) ?? null, challenged: e.challenged && (e.challenge_source ?? 0) === index };
}

/**
 * Every source a web market reads, exactly: the host, the full URL, what is
 * checked there, the source's public record on chain, and the agreement rule
 * that turns their readings into an outcome.
 */
export function SourcesPanel({ m }: { m: MarketView }) {
  const r = webRule(m.rule);
  const sources = ruleSources(r);
  const need = sourcesNeeded(r);
  const records = useLoad((s) => s.sources(), [], { refreshMs: 60_000 });
  const e = m.evidence;
  const claim = e?.claim_outcome.toUpperCase();
  const sharedHost = new Set(sources.map(recordHost)).size < sources.length;
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="sources">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <Globe size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
          <h2 id="sources" className="text-[24px]">
            {sources.length === 1 ? "What it reads" : `What it reads: ${sources.length} sources`}
          </h2>
        </div>
        {sources.length > 1 && (
          <span className="num rounded-sm px-2 py-1 text-[13px] font-medium text-soft" style={{ background: "rgb(255 255 255 / .06)" }}>
            {need === sources.length ? `${need} of ${sources.length} must agree` : need === 1 ? `any 1 of ${sources.length}` : `${need} of ${sources.length} must agree`}
          </span>
        )}
      </div>
      <p className="mt-3 text-[16px] leading-relaxed text-soft">{agreementLine(r)}</p>
      <p className="mt-1 text-[14px] leading-relaxed text-muted">
        {sources.length === 1
          ? `The same ${r.witnesses.length} listed witnesses fetch this one page; ${r.threshold} of them must sign the same result.`
          : `The same ${r.witnesses.length} listed witnesses fetch every source, and each source needs its own ${r.threshold} signed readings of the same result. The creator chose these sources; whether they are truly independent is for you to judge.`}
      </p>

      <ol className="mt-5 grid list-none grid-cols-1 gap-3 p-0">
        {sources.map((src, i) => {
          const host = recordHost(src);
          const rec = records.data?.find((x) => x.host.toLowerCase() === host) ?? null;
          const st = sourceState(e, i);
          return (
            <li key={`${i}-${src.url}`} className="min-w-0 rounded-md border border-line p-4">
              <div className="flex flex-wrap items-start justify-between gap-x-3 gap-y-2">
                <p className="min-w-0">
                  {sources.length > 1 && <span className="label mr-2">Source {i + 1}</span>}
                  <span className="num break-all text-[17px]">{src.host}</span>
                </p>
                {e && (
                  <span className="shrink-0 text-[13px]">
                    {st.challenged ? (
                      <span className="inline-flex items-center gap-1" style={{ color: "var(--p-accent)" }}>
                        <ShieldWarning size={15} weight="fill" aria-hidden /> showed the opposite
                      </span>
                    ) : st.posted ? (
                      <span className="inline-flex items-center gap-1" style={{ color: e.claim_outcome === "yes" ? "var(--yes)" : "var(--no)" }}>
                        <CheckCircle size={15} weight="fill" aria-hidden /> showed {claim} ({st.posted.sightings.length} readings)
                      </span>
                    ) : (
                      <span className="text-muted">no readings posted</span>
                    )}
                  </span>
                )}
              </div>
              <div className="mt-2 flex min-w-0 items-start gap-1">
                <a className="link num min-w-0 flex-1 break-all text-[13px]" href={src.url} target="_blank" rel="noreferrer">
                  GET {src.url}
                </a>
                <CopyButton text={src.url} label="source URL" />
              </div>
              <p className="mt-2 text-[15px] leading-relaxed [overflow-wrap:anywhere]">
                <span className="text-muted">Checks that </span>
                {src.check_text}.
              </p>
              <div className="mt-3 border-t border-line pt-3">
                {records.error && !records.data ? (
                  <p className="text-[13px] text-muted">The source records couldn't be loaded: {records.error}</p>
                ) : !records.data ? (
                  <p className="text-[13px] text-muted">Loading this source's record…</p>
                ) : !rec ? (
                  <p className="text-[13px] text-muted">
                    No record on chain yet: witness-signed evidence from {host} has never been posted. The record starts with the first evidence.
                  </p>
                ) : (
                  <>
                    <p className="flex flex-wrap items-center justify-between gap-2 text-[13px] text-muted">
                      <span>
                        Record of {host}
                        <Hint>
                          An observation history written only by witness-signed evidence, shared by every market that reads this host. Counts, not a rating: it has no effect on how
                          any market settles.
                        </Hint>
                      </span>
                      <ExplorerLink id={rec.account}>record account</ExplorerLink>
                    </p>
                    <dl className="mt-2 grid grid-cols-3 gap-3 text-[14px]">
                      <div>
                        <dt className="text-[12px] leading-tight text-muted">Settled YES</dt>
                        <dd className="num m-0">{rec.proofs}</dd>
                      </div>
                      <div>
                        <dt className="text-[12px] leading-tight text-muted">Disagreements</dt>
                        <dd className="num m-0" style={rec.disagreements ? { color: "var(--p-accent)" } : undefined}>
                          {rec.disagreements}
                        </dd>
                      </div>
                      <div>
                        <dt className="text-[12px] leading-tight text-muted">Retractions</dt>
                        <dd className="num m-0" style={rec.retractions ? { color: "var(--p-accent)" } : undefined}>
                          {rec.retractions}
                        </dd>
                      </div>
                    </dl>
                    <div className="mt-3">
                      <SourceReadingsBar s={rec} />
                    </div>
                    <p className="num mt-1.5 flex flex-wrap gap-x-3 gap-y-0.5 text-[12px] text-soft">
                      <span style={{ color: "var(--yes)" }}>{rec.sightings.holds} held</span>
                      <span style={{ color: "var(--no)" }}>{rec.sightings.does_not_hold} did not hold</span>
                      <span style={{ color: "var(--p-accent)" }}>{rec.sightings.malformed} unreadable</span>
                      <span className="text-muted">{rec.sightings.fetch_failed} fetch failed</span>
                    </p>
                  </>
                )}
              </div>
            </li>
          );
        })}
      </ol>
      {sharedHost && <p className="mt-3 text-[13px] text-muted">Two sources share a host, so they share one record: its counts cover both.</p>}
      <p className="mt-3 text-[13px] text-muted">
        <Link to="/sources" className="link">
          Every web source
        </Link>{" "}
        and what witnesses have seen there.
      </p>
    </section>
  );
}

/** The evidence a web-proof market was (or is being) settled on, per source, and an in-browser check of every signature. */
export function EvidencePanel({ m, slot }: { m: MarketView; slot: number }) {
  const { read } = useData();
  const now = useClock();
  const e = m.evidence;
  const witnesses = useLoad((s) => s.witnesses(), [], { refreshMs: 120_000 });
  const [checks, setChecks] = useState<{ claim: Record<number, SignatureCheck[]>; challenge: SignatureCheck[] } | null>(null);
  const [verifying, setVerifying] = useState(false);
  const [verifyError, setVerifyError] = useState<string | null>(null);
  const rule = webRule(m.rule);
  const sources = ruleSources(rule);
  const need = sourcesNeeded(rule);
  const key = e ? `${e.posted_slot}-${e.challenged_ts}-${evidenceBySource(e).length}` : "";
  useEffect(() => setChecks(null), [key]);

  const verified = useMemo(() => {
    if (!checks) return null;
    const all = [...Object.values(checks.claim).flat(), ...checks.challenge];
    return { ok: all.filter((c) => c.ok && c.listed).length, total: all.length };
  }, [checks]);

  if (!e) {
    const closed = m.close_ts <= now;
    const grace = m.close_ts + rule.grace_secs;
    const from = rule.observe_after > 0 ? rule.observe_after : 0;
    const hosts = andList([...new Set(sources.map((x) => x.host))]);
    const where = sources.length === 1 ? hosts : need === sources.length ? `each of ${hosts}` : need === 1 ? `any of ${hosts}` : `${need} of ${hosts}`;
    const perSource = sources.length > 1 ? " for each source" : "";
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
            ? `No evidence yet. Once ${where} publishes the final record, any keeper can collect ${rule.threshold} of ${rule.witnesses.length} witness signatures${perSource} and post them; the first evidence stops trading.`
            : closed
              ? <>No evidence yet. NO evidence can be posted from <When ts={m.close_ts + rule.max_age_secs} />; YES evidence must have been fetched before close.</>
              : `No evidence yet. YES evidence is ${rule.threshold} signed readings${perSource} fetched before close showing the check holds.`}{" "}
          {from > 0 && <>Readings fetched before <When ts={from} /> don't count. </>}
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
  // Too few sources by the evidence deadline: no longer waiting, it settles INVALID (as phase() says).
  const outcome = settlesAs(e) === "waiting" && now > m.close_ts + rule.grace_secs ? "invalid" : settlesAs(e);
  const groups = evidenceBySource(e);
  const complete = evidenceComplete(e);
  const readings = groups.reduce((a, g) => a + g.sightings.length, 0);
  const challengeSrc = e.challenge_source ?? 0;
  const multi = sources.length > 1;

  async function verify() {
    setVerifying(true);
    setVerifyError(null);
    try {
      // Signatures come from the record on chain (the gateway's view leaves them out).
      const full = await read((s) => s.evidence(m));
      if (!full) throw new Error("No evidence record was found on chain for this market.");
      // Each reading is checked against the statement of the source it read.
      const claim: Record<number, SignatureCheck[]> = {};
      for (const g of evidenceBySource(full)) {
        const src = sources[g.source];
        if (!src) throw new Error(`The evidence names source ${g.source + 1}, which this market doesn't list.`);
        claim[g.source] = verifySightings({ url: src.url, check: src.check, witnesses: rule.witnesses }, g.sightings, claimResult);
      }
      const cs = sources[full.challenge_source ?? 0];
      const challenge = cs ? verifySightings({ url: cs.url, check: cs.check, witnesses: rule.witnesses }, full.challenge_sightings, challengeResult) : [];
      setChecks({ claim, challenge });
    } catch (err) {
      setVerifyError(err instanceof Error ? err.message : String(err));
    } finally {
      setVerifying(false);
    }
  }

  return (
    <section className="card p-5 sm:p-6" aria-labelledby="evidence">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <FileMagnifyingGlass size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
          <h2 id="evidence" className="text-[24px]">
            Evidence
          </h2>
        </div>
        <span className="rounded-sm px-2 py-1 text-[13px] font-medium" style={{ color: OUTCOME_COLOR[outcome], background: "rgb(255 255 255 / .06)" }}>
          {outcome === "waiting" ? "Waiting for more sources" : `Settles ${outcome.toUpperCase()}`}
        </span>
      </div>

      <div className="mt-4 rounded-md border border-line p-4">
        <p className="text-[17px]">{p.title}</p>
        <p className="mt-1 text-[15px] text-soft">{p.body}</p>
        {p.cmd && (
          <div className="mt-3">
            <CliCommand cmd={p.cmd} />
            <p className="mt-1.5 text-[13px] text-muted">Claims and challenges carry witness signatures, so keepers and the CLI post them; this page shows where they stand.</p>
          </div>
        )}
      </div>

      <dl className="mt-5 grid grid-cols-2 gap-4 sm:grid-cols-4">
        <Fact k="Claim">
          <span style={{ color: e.claim_outcome === "yes" ? "var(--yes)" : "var(--no)" }}>
            {e.claim_outcome.toUpperCase()}: the check {e.claim === "holds" ? "holds" : "does not hold"}
          </span>
        </Fact>
        <Fact k="Posted by">
          <ExplorerLink id={e.posted_by} />
        </Fact>
        <Fact k="First posted">
          <Rel ts={e.posted_ts}>{relative(e.posted_ts)}</Rel>
        </Fact>
        {multi ? (
          <Fact k="Sources shown">
            <span className="num">
              {groups.length} of {need} needed
            </span>
            <span className="block text-[13px]" style={{ color: complete ? "var(--yes)" : "var(--p-muted)" }}>
              {complete ? "complete" : "not complete yet"}
            </span>
          </Fact>
        ) : (
          <Fact k="Readings">
            <span className="num">
              {readings} (needs {rule.threshold} of {rule.witnesses.length})
            </span>
          </Fact>
        )}
      </dl>

      {multi && (
        <ol className="mt-5 grid list-none grid-cols-1 gap-2 p-0 sm:grid-cols-3" aria-label="Sources in this claim">
          {sources.map((src, i) => {
            const st = sourceState(e, i);
            const color = st.challenged ? "var(--p-accent)" : st.posted ? (e.claim_outcome === "yes" ? "var(--yes)" : "var(--no)") : "var(--line-strong)";
            return (
              <li key={i} className="min-w-0 rounded-md border border-line px-3 py-2.5" style={{ borderLeft: `3px solid ${color}` }}>
                <p className="label">Source {i + 1}</p>
                <p className="num truncate text-[14px]" title={src.url}>
                  {src.host}
                </p>
                <p className="text-[13px]" style={{ color: st.posted || st.challenged ? color : undefined }}>
                  {st.challenged ? "showed the opposite" : st.posted ? `showed ${e.claim_outcome.toUpperCase()}, ${st.posted.sightings.length} readings` : <span className="text-muted">not posted yet</span>}
                </p>
              </li>
            );
          })}
        </ol>
      )}

      {groups.map((g) => {
        const src = sources[g.source];
        return (
          <div key={g.source} className={multi ? "mt-6 border-t border-line pt-5" : "mt-6"}>
            <h3 className="text-[18px]">{multi ? `Claim readings · source ${g.source + 1}` : "Claim readings"}</h3>
            {multi && src && (
              <p className="num mt-1 break-all text-[13px] text-muted">
                GET {src.url} · {g.sightings.length} of {rule.threshold} needed
              </p>
            )}
            <SightingTable rows={g.sightings} witnesses={witnesses.data} checks={checks?.claim[g.source] ?? null} label={multi ? `Claim readings, source ${g.source + 1}` : "Claim readings"} />
          </div>
        );
      })}

      {e.challenged && (
        <div className="mt-6 border-t border-line pt-5">
          <h3 className="flex items-center gap-2 text-[18px]">
            <ShieldWarning size={20} style={{ color: "var(--p-accent)" }} aria-hidden /> Challenge readings{multi ? ` · source ${challengeSrc + 1}` : ""}
          </h3>
          {multi && sources[challengeSrc] && <p className="num mt-1 break-all text-[13px] text-muted">GET {sources[challengeSrc].url}</p>}
          <dl className="mt-3 grid grid-cols-2 gap-4 sm:grid-cols-4">
            <Fact k="Challenger">{e.challenger ? <ExplorerLink id={e.challenger} /> : "–"}</Fact>
            <Fact k="Challenged">
              <Rel ts={e.challenged_ts}>{relative(e.challenged_ts)}</Rel>
            </Fact>
            <Fact k="Readings">
              <span className="num">
                {e.challenge_sightings.length} (needs f + 1 = {rule.challenge_threshold})
              </span>
            </Fact>
            <Fact k="Result">
              <span style={{ color: "var(--p-accent)" }}>INVALID, nothing forfeited</span>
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
        Your browser rebuilds each statement (version {STATEMENT_VERSION}, value at most {MAX_EXTRACTED_BYTES} bytes) from the URL and check of the source it read and the witness's
        reading, hashes it as keccak256("predicant-witness-statement-v2" ‖ borsh(statement)) and recovers the secp256k1 key that signed it. No server is trusted: the signatures are
        read from the evidence account on Solana. <ExplorerLink id={m.address}>Market account</ExplorerLink>
      </p>
    </section>
  );
}

/**
 * The trust assumption of a web-proof market, stated plainly: which witnesses,
 * run by whom, how many may be faulty, what a claim and a challenge need, and
 * what the witnesses are paid.
 */
export function TrustPanel({ m }: { m: MarketView }) {
  const r = webRule(m.rule);
  const witnesses = useLoad((s) => s.witnesses(), [], { refreshMs: 120_000 });
  const pay = useLoad((s) => s.witnessPayments(m), [m.address, m.status], { market: m.address, refreshMs: 60_000 });
  const n = r.witnesses.length;
  const f = r.fault_tolerance ?? faultTolerance(n, r.threshold);
  const listed = r.witnesses.map((a) => ({ address: a, w: witnesses.data?.find((x) => x.address.toLowerCase() === a.toLowerCase()) ?? null }));
  const operators = new Set(listed.map((x) => x.w?.operator).filter(Boolean) as string[]);
  const oneOperator = witnesses.data && operators.size === 1 && listed.every((x) => x.w);
  const paidCount = pay.data?.filter((p) => p.paid).length ?? null;
  const fee = m.witness_fee ?? null;
  const payEnds = m.close_ts + r.grace_secs + WITNESS_PAY_WINDOW_SECS;
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="trust">
      <div className="flex items-center gap-2">
        <UsersThree size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
        <h2 id="trust" className="text-[24px]">
          Who this market trusts
        </h2>
      </div>
      <p className="mt-3 text-[16px] leading-relaxed text-soft">
        The outcome follows from signatures by the {n} witness{n === 1 ? "" : "es"} listed when the market was created, with no discretionary adjudication.{" "}
        {f === 0 ? (
          <>
            Every one of them must sign a claim, so the market trusts all {n}: if any one is faulty or dishonest it can stall or void the market, and {n === 1 ? "it alone" : `all ${n} together`}{" "}
            could sign a false result.
          </>
        ) : (
          <>
            It stays correct if at most {f} of the {n} are faulty or dishonest; {r.threshold} colluding witnesses could sign a false result.
          </>
        )}
      </p>

      <dl className="mt-5 grid grid-cols-1 gap-4 border-y border-line py-4 sm:grid-cols-3">
        <div>
          <dt className="label">Tolerates</dt>
          <dd className="num m-0 mt-1 text-[20px]">
            {f} faulty of {n}
          </dd>
          <dd className="m-0 text-[13px] text-muted">n ≥ 3f + 1</dd>
        </div>
        <div>
          <dt className="label">A claim needs</dt>
          <dd className="num m-0 mt-1 text-[20px]">n − f = {r.threshold}</dd>
          <dd className="m-0 text-[13px] text-muted">signed readings of one result{ruleSources(r).length > 1 ? ", on each source that counts" : ""}</dd>
        </div>
        <div>
          <dt className="label">A challenge needs</dt>
          <dd className="num m-0 mt-1 text-[20px]" style={{ color: "var(--p-accent)" }}>
            f + 1 = {r.challenge_threshold}
          </dd>
          <dd className="m-0 text-[13px] text-muted">opposite readings{ruleSources(r).length > 1 ? " on any listed source" : ""} in the challenge window → INVALID</dd>
        </div>
      </dl>

      <div className="mt-4 overflow-x-auto">
        <table className="w-full min-w-[620px] text-left text-[14px]" aria-label="Listed witnesses">
          <thead>
            <tr className="text-[13px] text-muted">
              <th className="pb-2 font-medium">Witness</th>
              <th className="pb-2 font-medium">Operator</th>
              <th className="pb-2 text-right font-medium">Stake</th>
              <th className="pb-2 text-right font-medium">Attestations</th>
              <th className="pb-2 text-right font-medium">
                Paid
                <Hint>Each listed witness is paid once, for one timely signed reading of any result (a failed fetch included), to its operator. It is not evidence and doesn't touch the outcome.</Hint>
              </th>
            </tr>
          </thead>
          <tbody>
            {listed.map(({ address, w }) => {
              const paid = pay.data?.find((p) => p.address.toLowerCase() === address.toLowerCase());
              return (
                <tr key={address} className="border-t border-line align-top">
                  <td className="py-2.5 pr-3">
                    <span className="block">{w?.name || "Not in the registry"}</span>
                    <span className="flex items-center">
                      <span className="num text-[12px] text-muted" title={address}>
                        {address.slice(0, 10)}…{address.slice(-6)}
                      </span>
                      <CopyButton text={address} label="witness address" />
                    </span>
                  </td>
                  <td className="py-2.5 pr-3 text-[13px]">{w ? <ExplorerLink id={w.operator} /> : "–"}</td>
                  <td className="num py-2.5 pr-3 text-right">{w ? `${sol(w.stake)} SOL` : "–"}</td>
                  <td className="num py-2.5 pr-3 text-right">{w ? w.attestations.toLocaleString("en-US") : "–"}</td>
                  <td className="py-2.5 text-right text-[13px]">
                    {!paid ? (
                      <span className="text-muted">…</span>
                    ) : paid.paid ? (
                      <span className="inline-flex items-center gap-1" style={{ color: "var(--yes)" }}>
                        <CheckCircle size={15} weight="fill" aria-hidden /> paid
                      </span>
                    ) : (
                      <span className="text-muted">not yet</span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>

      <p className="mt-4 text-[14px] leading-relaxed text-soft">
        {fee !== null && fee > 0 ? (
          <>
            Witness pay: <span className="num text-ink">{usd(fee)} {CASH}</span> to each listed witness's operator, once, from a budget of{" "}
            <span className="num text-ink">{usd(fee * n)} {CASH}</span> the creator funded at opening.{" "}
            {paidCount !== null && (
              <>
                Paid so far: <span className="num text-ink">{paidCount}</span> of {n}
                {m.witness_budget !== undefined && <> ({usd(m.witness_budget)} {CASH} left)</>}.{" "}
              </>
            )}
            Unclaimed pay returns to the creator after <When ts={payEnds} />.
          </>
        ) : (
          "This market funded no witness pay."
        )}
      </p>
      {oneOperator && (
        <p className="mt-3 flex gap-2 rounded-md border border-line p-3 text-[14px] leading-relaxed" style={{ background: "color-mix(in oklab, var(--p-accent) 7%, var(--p-surface))" }}>
          <Warning size={18} className="mt-0.5 shrink-0" style={{ color: "var(--p-accent)" }} aria-hidden />
          <span>
            All {n} listed witnesses have the same operator, so they are not independent: in practice this market trusts that one operator.
            {config.cluster === "devnet" && " On devnet, every listed witness is run by one operator on one server."}
          </span>
        </p>
      )}
      {!oneOperator && config.cluster === "devnet" && (
        <p className="mt-3 text-[13px] text-muted">On devnet, the listed witnesses are run by one operator on one server, so the fault tolerance above is a property of the rule, not of the setup.</p>
      )}
    </section>
  );
}

/** Three short cases (YES, NO, INVALID) generated from the market's own rule. */
export function SettleExamples({ m }: { m: MarketView }) {
  const examples = settleExamples(webRule(m.rule), m.close_ts, m.invalid);
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="examples">
      <h2 id="examples" className="text-[24px]">
        How it settles, by example
      </h2>
      <p className="mt-2 text-[14px] text-muted">Written from this market's rule. The rule above is what the program checks.</p>
      <div className="mt-4 grid grid-cols-1 gap-3 md:grid-cols-3">
        {examples.map((x) => (
          <article key={x.outcome} className="rounded-md border border-line p-4" style={{ borderTop: `2px solid ${OUTCOME_COLOR[x.outcome]}` }}>
            <h3 className="text-[16px]" style={{ color: OUTCOME_COLOR[x.outcome] }}>
              {x.title}
            </h3>
            <p className="mt-2 text-[14px] leading-relaxed text-soft [overflow-wrap:anywhere]">{x.body}</p>
          </article>
        ))}
      </div>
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
