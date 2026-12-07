/**
 * Web-proof markets in the browser: the rule in words and as code (the same
 * text as crates/predicant-sdk render.rs and view.rs, so the web app and the
 * CLI say the same thing), witness signature checks, and the one-click
 * templates the create page offers.
 */
import { secp256k1 } from "@noble/curves/secp256k1";
import { keccak_256 } from "@noble/hashes/sha3";
import { addressBytes, bytesToHex, hexToBytes, statementDigest, WebStatement } from "./eventspec";
import { fmtScaled } from "./format";
import { airportName, ICAO } from "./airports";
import { ecbCloseTs, fxAmount, validDate, weekdayDayMonth } from "./fx";
import type { CheckJson, CmpName, EvidenceView, InvalidTerms, MarketLabels, SelectJson, SightingView, SourceEvidenceView, SourceView, TestJson, WebMode, WebRuleView } from "./types";

export const CMP_SYMBOL: Record<CmpName, string> = { gte: "≥", gt: ">", lte: "≤", lt: "<", eq: "=", ne: "≠" };
export const CMP_WORDS: Record<CmpName, string> = { gte: "at or above", gt: "above", lte: "at or below", lt: "below", eq: "exactly", ne: "anything but" };

export const WEB_RESULT = { holds: 1, does_not_hold: 2, malformed: 3, fetch_failed: 4 } as const;
export const WEB_RESULT_NAMES = ["unknown", "holds", "does_not_hold", "malformed", "fetch_failed"] as const;

/** Program constants (instructions/web.rs, create_market.rs, trade.rs). */
export const CONTRADICTION_WINDOW_SECS = 60;
export const MAX_WITNESSES = 5;
/** At most 4 readings per claim, so the evidence fits in one transaction. */
export const MAX_THRESHOLD = 4;
/** ~2 minutes at 200 ms slots. */
export const MIN_WEB_CHALLENGE_SLOTS = 600;
/** create_market::MIN_PRICE_CHALLENGE_SLOTS */
export const MIN_PRICE_CHALLENGE_SLOTS = 600;
/** create_market::MIN_NO_WINDOW_SECS: a before-deadline NO's posting window, at least. */
export const MIN_NO_WINDOW_SECS = 300;
export const MAX_FEE_RATE_BPS = 700;
/** After close + grace, how long listed witnesses may still be paid before the creator takes back the rest. */
export const WITNESS_PAY_WINDOW_SECS = 86_400;
/** Default horizon of a witness that set none (Witness::DEFAULT_MAX_OBLIGATION_SECS): 60 days. */
export const DEFAULT_MAX_OBLIGATION_SECS = 60 * 86_400;
/** create_market::OBLIGATION_MARGIN_SECS */
export const OBLIGATION_MARGIN_SECS = 3_600;

export function fmtTimeUtc(ts: number): string {
  const d = new Date(ts * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getUTCFullYear()}-${p(d.getUTCMonth() + 1)}-${p(d.getUTCDate())} ${p(d.getUTCHours())}:${p(d.getUTCMinutes())}:${p(d.getUTCSeconds())} UTC`;
}

/** 3600 → "1 hour", 90 → "90 seconds", 172800 → "2 days" (render::fmt_duration). */
export function fmtDuration(secs: number): string {
  const plural = (n: number, unit: string) => `${n} ${unit}${n === 1 ? "" : "s"}`;
  if (secs % 86_400 === 0 && secs >= 86_400) return plural(secs / 86_400, "day");
  if (secs % 3_600 === 0 && secs >= 3_600) return plural(secs / 3_600, "hour");
  if (secs % 60 === 0 && secs >= 60) return plural(secs / 60, "minute");
  return plural(secs, "second");
}

/** Faulty witnesses a market with `n` witnesses and claim threshold `k` tolerates (web::fault_tolerance): f = n − k. */
export function faultTolerance(n: number, k: number): number {
  return Math.max(n - k, 0);
}

/** Opposite readings a challenge needs (web::challenge_threshold): f + 1. */
export function challengeThreshold(n: number, k: number): number {
  return faultTolerance(n, k) + 1;
}

/**
 * Claim thresholds the program accepts for n witnesses (create_market::validate):
 * 1 ≤ k ≤ min(n, 4) with n ≥ 3f + 1, f = n − k. Smallest k (largest f) first.
 */
export function validThresholds(n: number): number[] {
  const out: number[] = [];
  for (let k = 1; k <= Math.min(n, MAX_THRESHOLD); k++) if (n >= 3 * (n - k) + 1) out.push(k);
  return out;
}

/** The default threshold: the one that tolerates the most faulty witnesses (null when none is valid). */
export function defaultThreshold(n: number): number | null {
  return validThresholds(n)[0] ?? null;
}

export function hostOf(url: string): string {
  return url.replace(/^https:\/\//, "").split(/[/?#]/)[0] ?? url;
}

/**
 * state::url_host: the lowercase host of an https URL, or null. Refuses what a
 * URL parser could read differently: credentials (@), backslashes, ports other
 * than 443, characters outside a plain host name, hosts without a dot.
 */
export function urlHost(url: string): string | null {
  if (!url.startsWith("https://")) return null;
  const rest = url.slice(8);
  const authority = rest.split(/[/?#]/)[0];
  if (authority.includes("@") || authority.includes("\\") || rest.includes("\\")) return null;
  const colon = authority.indexOf(":");
  const host = colon < 0 ? authority : authority.slice(0, colon);
  const port = colon < 0 ? null : authority.slice(colon + 1);
  if (port !== null && port !== "443") return null;
  if (!host || host.length > 100 || !/^[A-Za-z0-9.-]+$/.test(host) || !host.includes(".")) return null;
  return host.toLowerCase();
}

/** Rust's `{:?}` for a string: quotes plus escapes. */
export function rustDebug(s: string): string {
  let out = '"';
  for (const ch of s) {
    const c = ch.codePointAt(0)!;
    if (ch === '"') out += '\\"';
    else if (ch === "\\") out += "\\\\";
    else if (ch === "\n") out += "\\n";
    else if (ch === "\r") out += "\\r";
    else if (ch === "\t") out += "\\t";
    else if (ch === "\0") out += "\\0";
    else if (c < 0x20 || c === 0x7f) out += `\\u{${c.toString(16)}}`;
    else out += ch;
  }
  return out + '"';
}

// ---------------------------------------------------------------- the check in words

/** render::select_short */
export function selectShort(sel: SelectJson): string {
  if (sel.type === "pointer") return sel.pointer === "" ? "(top level)" : sel.pointer;
  return `${sel.array}[${sel.key}=${sel.key_value}]${sel.field}`;
}

/** render::check_short */
export function checkShort(c: CheckJson): string {
  if (c.type === "text_contains") return `page shows "${c.text}"`;
  if (c.test.type === "equals") return `${selectShort(c.select)} = ${c.test.value}`;
  if (c.test.type === "floor") return `⌊${selectShort(c.select)}⌋ ${CMP_SYMBOL[c.test.cmp]} ${c.test.value}`;
  return `${selectShort(c.select)} ${CMP_SYMBOL[c.test.cmp]} ${fmtScaled(BigInt(c.test.value), -c.test.decimals)}`;
}

function selectWords(sel: SelectJson): string {
  if (sel.type === "pointer") return sel.pointer === "" ? "the whole document" : `the value at ${sel.pointer}`;
  return `in the list at ${sel.array === "" ? "the top level" : sel.array}, the one item whose ${sel.key} is ${sel.key_value} (no match or several matches make the page unreadable), ${
    sel.field === "" ? "that item" : `its value at ${sel.field}`
  }`;
}

/** render::check_text: the check in words. */
export function checkText(c: CheckJson): string {
  if (c.type === "text_contains") {
    return `the page ${c.visible ? "as a reader sees it (scripts, styles and tags removed)" : "source"} contains the text "${c.text}" (${
      c.case_insensitive ? "ignoring case" : "case-sensitive"
    }); a page without "${c.marker}" on it doesn't count`;
  }
  const what = selectWords(c.select);
  const guard = c.guard ? ` (the page only counts once ${selectWords(c.guard.select)} is ${c.guard.equals})` : "";
  const body =
    c.test.type === "equals"
      ? `the response is strict JSON and ${what} is exactly ${c.test.value}`
      : c.test.type === "floor"
        ? `the response is strict JSON and ${what} is a number whose whole part is ${CMP_WORDS[c.test.cmp]} ${c.test.value}`
        : `the response is strict JSON and ${what} is a number${c.test.allow_string ? " (or a string holding a plain decimal)" : ""} ${CMP_WORDS[c.test.cmp]} ${fmtScaled(
          BigInt(c.test.value),
          -c.test.decimals,
        )}`;
  return `${body}${guard}`;
}

/** A source as a rule lists it: where, and what is checked there. */
export type SourceFields = { url: string; check: CheckJson };

/**
 * Every source a web rule view lists. A view written before sources were lists
 * (an older gateway) has only url and check: that one source.
 */
export function ruleSources(r: Pick<WebRuleView, "url" | "check"> & { sources?: SourceView[] | SourceFields[] }): SourceView[] {
  const list: SourceFields[] = r.sources && r.sources.length ? r.sources : r.url ? [{ url: r.url, check: r.check }] : [];
  return list.map((x) => ({ url: x.url, host: hostOf(x.url), check: x.check, check_text: checkText(x.check) }));
}

/** How many listed sources must each show the result (every one, for a view without the field). */
export function sourcesNeeded(r: { sources_needed?: number; sources?: unknown[] }): number {
  return r.sources_needed ?? Math.max(r.sources?.length ?? 1, 1);
}

/** The agreement of sources in one line: "Settles when 2 of 2 sources agree; …". */
/** When opposite readings count against a claim, as a phrase after "saw the opposite": final-result
 * claims are contradicted around the claim, before-deadline NO claims by the check holding before
 * close (a before-deadline YES can't be challenged). */
export function challengeWhen(mode: WebMode | undefined): string {
  return mode === "before_deadline" ? "before close" : "around the claim";
}

export function agreementLine(r: Pick<WebRuleView, "url" | "check"> & { sources?: SourceView[]; sources_needed?: number; mode?: WebMode }): string {
  const count = ruleSources(r).length;
  const need = sourcesNeeded(r);
  const voids =
    r.mode === "before_deadline"
      ? "a YES can't be voided once shown; a NO is voided if witnesses saw it hold on any listed source before close"
      : "any listed source showing the opposite around the claim voids it";
  if (count <= 1) {
    return r.mode === "before_deadline"
      ? "Settles on this one source; a YES can't be voided once shown, and f + 1 witnesses who saw it hold before close void a NO."
      : "Settles on this one source; witnesses seeing the opposite on it (f + 1 of them, around the claim) void a claim.";
  }
  if (need === 1) return `Settles when any 1 of ${count} sources shows the result; ${voids}.`;
  return `Settles when ${need} of ${count} sources agree; ${voids}.`;
}

/** render::title for a web-proof rule. */
export function webTitle(r: WebRuleFields, closeTs: number): string {
  const sources = ruleSources(r);
  const when = fmtTimeUtc(closeTs);
  const s = sources[0];
  if (!s) return `Web market by ${when}`;
  // render::title: a first source built exactly from a template gets its plain question,
  // however many sources back it up.
  const known = recognize({ url: s.url, check: s.check, mode: r.mode });
  if (known) return known.headline(when);
  if (sources.length > 1) return `${hostOf(s.url)} — ${checkShort(s.check)} by ${when} (and ${sources.length - 1} more source${sources.length > 2 ? "s" : ""})`;
  return `${hostOf(s.url)} — ${checkShort(s.check)} by ${when}`;
}

type WebRuleFields = Pick<WebRuleView, "url" | "check" | "witnesses" | "threshold" | "max_age_secs" | "grace_secs" | "mode"> & {
  observe_after?: number;
  sources?: SourceView[];
  sources_needed?: number;
};

/** "each of these 2 sources", "any one of these 3 sources", "at least 2 of these 3 sources" (render::rule_text). */
function howManySources(count: number, needed: number): string {
  if (needed === count) return `each of these ${count} sources`;
  if (needed === 1) return `any one of these ${count} sources`;
  return `at least ${needed} of these ${count} sources`;
}

/** render::rule_text for a web-proof rule. */
/** What every token redeems for if a market settles INVALID (matches render.rs `invalid_payout`). */
export function invalidPayout(half: boolean): string {
  return half
    ? "nobody wins, and every YES and NO token redeems for half"
    : "nobody wins, each YES token redeems for the market's own YES price averaged over the hours before trading ended, and each NO token for the rest";
}

/** `half`: the market pays half on INVALID (opened before the price average); new markets don't. */
export function webRuleText(r: WebRuleFields, closeTs: number, half = false): string {
  const when = fmtTimeUtc(closeTs);
  const n = r.witnesses.length;
  const k = r.threshold;
  const f = faultTolerance(n, k);
  const challenge = challengeThreshold(n, k);
  const grace = fmtDuration(r.grace_secs);
  const sources = ruleSources(r);
  let fetching: string;
  let didNot: string;
  if (sources.length === 1) {
    const s = sources[0];
    fetching = `fetching ${s.url} (plain GET, no login) returned a successful response where ${checkText(s.check)}`;
    didNot = "that it did not";
  } else {
    const list = sources.map((s, i) => `(${i + 1}) ${s.url}, where ${checkText(s.check)}`).join("; ");
    const howMany = howManySources(sources.length, sourcesNeeded(r));
    fetching = `fetching ${howMany} (plain GET, no login; each source with its own readings) returned a successful response where its check holds: ${list}`;
    didNot = `that it did not, on ${howMany}`;
  }
  const list = r.witnesses.join(", ");
  const observeAfter = r.observe_after ?? 0;
  const from = observeAfter > 0 ? ` Readings fetched before ${fmtTimeUtc(observeAfter)} don't count, a challenge's included.` : "";
  const evidence =
    r.mode === "final_result"
      ? `This market reads a final record. YES if ${k} of these ${n} registered witnesses sign that ${fetching}; NO if ${k} sign ${didNot}. Either can be posted until ${grace} after ${when}; the first reading posted stops trading.${from}`
      : `YES if ${k} of these ${n} registered witnesses sign that, before ${when}, ${fetching}. NO if ${k} sign ${didNot}, fetched after ${when} and posted within ${grace} of it.${from}`;
  const tolerance =
    f === 0
      ? `Every listed witness must sign, so the market trusts all ${n} of them; any one dissenting reading voids it.`
      : `It stays correct if at most ${f} of the ${n} witnesses are faulty or dishonest.`;
  // web::challenge_window: a final result is challenged by readings from around the
  // claim; a before-deadline NO by readings that it held before close; a
  // before-deadline YES can't be challenged.
  const challengeRule =
    r.mode === "final_result"
      ? `During the challenge window, ${challenge} listed witnesses who saw the opposite on any listed source, from 60 seconds before the claim's readings ` +
        "until 60 seconds after it was posted, settle the market INVALID; nothing is forfeited."
      : "A YES claim can't be challenged: its readings already show the check held at that moment, and a later or different reading can't undo that. " +
        `Against a NO claim, ${challenge} listed witnesses who saw the check hold on any listed source before ${when} settle the market INVALID during the challenge window; nothing is forfeited.`;
  // render::rule_text_with: what a game template's NO covers that a reader might not expect.
  const first = sources[0];
  const note = first ? recognize({ url: first.url, check: first.check, mode: r.mode })?.noNote : undefined;
  return (
    `${evidence}${note ? ` ${note}` : ""} Readings must be posted within ${r.max_age_secs} seconds of being fetched. ${tolerance} ${challengeRule} ` +
    `If no readable evidence arrives in time (for example the site was down), the market ` +
    `settles INVALID too: ${invalidPayout(half)}. No one adjudicates: the outcome follows from the listed witnesses' signatures. Witnesses: ${list}.`
  );
}

/** The readability precondition and the check of one source, as view::rule_symbolic lists them. */
function symbolicLines(c: CheckJson): [string, string] {
  const selectExpr = (sel: SelectJson) =>
    sel.type === "pointer" ? `json_pointer(${rustDebug(sel.pointer)})` : `json_pointer(only(item in json_pointer(${rustDebug(sel.array)}) where item${sel.key} == ${sel.key_value}), ${rustDebug(sel.field)})`;
  if (c.type === "text_contains") {
    const f = c.case_insensitive ? "lowercase" : "nfc";
    const body = c.visible ? "visible_text(body)" : "body";
    return [`${f}(${body}) contains ${rustDebug(c.marker)}`, `${f}(${body}) contains ${rustDebug(c.text)}`];
  }
  const pre = c.guard ? `strict_json(body) and ${selectExpr(c.guard.select)} == ${c.guard.equals}` : "strict_json(body)";
  const line =
    c.test.type === "equals"
      ? `${selectExpr(c.select)} == ${c.test.value}`
      : c.test.type === "floor"
        ? `floor(number(${selectExpr(c.select)})) ${CMP_SYMBOL[c.test.cmp]} ${c.test.value}`
        : `fixed_point(${c.test.allow_string ? "number_or_numeric_string" : "number"}(${selectExpr(c.select)}), ${c.test.decimals}) ${CMP_SYMBOL[c.test.cmp]} ${c.test.value}`;
  return [pre, line];
}

/** view::rule_symbolic for a web-proof rule. */
export function webRuleSymbolic(r: WebRuleFields, closeTs: number, createdTs: number): string {
  const close = fmtTimeUtc(closeTs);
  const created = fmtTimeUtc(Math.max(createdTs, r.observe_after ?? 0));
  const sources = ruleSources(r);
  const srcBlock = sources.flatMap((src, i) => {
    const [pre, line] = symbolicLines(src.check);
    return [`source ${i + 1}    GET ${src.url}  (no cookies, no redirects)`, `readable    http_status in 200..299 and ${pre}`, `check       ${line}`];
  });
  const agree = sources.length === 1 ? "" : `, on >= ${sourcesNeeded(r)} of the ${sources.length} sources (each with its own readings)`;
  const n = r.witnesses.length;
  const k = r.threshold;
  const windows =
    r.mode === "final_result"
      ? `mode        final_result\nYES  iff    >= ${k} witnesses sign check == true${agree}\nNO   iff    >= ${k} witnesses sign check == false${agree}\n            fetched >= ${created}, posted by close + ${r.grace_secs}s; first evidence stops trading`
      : `mode        before_deadline\nYES  iff    >= ${k} witnesses sign check == true${agree}, fetched in [${created}, ${close})\nNO   iff    >= ${k} witnesses sign check == false${agree}, fetched >= ${close},\n            posted in [close + ${r.max_age_secs}s, close + ${r.grace_secs}s]`;
  return [
    "rule        web_proof",
    ...srcBlock,
    "            (unreadable or failed fetches are never evidence either way)",
    `witnesses   n = ${n}, tolerates f = ${faultTolerance(n, k)} faulty (n >= 3f + 1):`,
    ...r.witnesses.map((w) => `              ${w}`),
    `freshness   posted_at - fetched_at <= ${r.max_age_secs}s`,
    windows,
    ...(r.mode === "final_result"
      ? [
          `challenge   >= ${challengeThreshold(n, k)} (f + 1) witnesses sign check == opposite on any listed source, fetched >= ${created} and in`,
          "            [claim's first reading - 60s, max(its last reading, completion) + 60s],",
          "            during the challenge window -> INVALID (nothing forfeited)",
        ]
      : [
          "challenge   against YES: none (its readings show the check held at that moment)",
          `            against NO:  >= ${challengeThreshold(n, k)} (f + 1) witnesses sign check == true on any listed source,`,
          `            fetched in [${created}, ${close}), during the challenge window -> INVALID (nothing forfeited)`,
        ]),
    `INVALID     no evidence by close + ${r.grace_secs}s`,
  ].join("\n");
}

/** view::rule_json's fields for a web-proof rule (what the gateway shows as `rule`). */
export function webRuleView(r: {
  sources: SourceFields[];
  sources_needed: number;
  witnesses: string[];
  threshold: number;
  max_age_secs: number;
  grace_secs: number;
  mode: WebMode;
  observe_after: number;
}): WebRuleView {
  const n = r.witnesses.length;
  const sources = r.sources.map((x) => ({ url: x.url, host: hostOf(x.url), check: x.check, check_text: checkText(x.check) }));
  const first = sources[0];
  return {
    url: first?.url ?? "",
    host: first?.host ?? "",
    check: first?.check as CheckJson,
    check_text: first?.check_text ?? "",
    sources,
    sources_needed: r.sources_needed,
    witnesses: r.witnesses,
    threshold: r.threshold,
    max_age_secs: r.max_age_secs,
    grace_secs: r.grace_secs,
    mode: r.mode,
    observe_after: r.observe_after,
    fault_tolerance: faultTolerance(n, r.threshold),
    challenge_threshold: challengeThreshold(n, r.threshold),
  };
}

/** The evidence's readings per source (a view written before sources were lists has one: the first source). */
export function evidenceBySource(e: EvidenceView): SourceEvidenceView[] {
  return e.evidence && e.evidence.length ? e.evidence : [{ source: 0, sightings: e.sightings }];
}

/** Whether enough sources have shown the claim (a view without the field: yes, it had one source). */
export function evidenceComplete(e: EvidenceView): boolean {
  return e.complete ?? true;
}

// ---------------------------------------------------------------- signatures

export function addressHex(b: Uint8Array): string {
  return `0x${bytesToHex(b)}`;
}

/** Ethereum-style address of an uncompressed secp256k1 public key (65 bytes, 0x04 ‖ x ‖ y). */
export function addressOfPublicKey(uncompressed: Uint8Array): string {
  return addressHex(keccak_256(uncompressed.subarray(1)).subarray(12));
}

/**
 * The address that signed `digest` (r ‖ s ‖ v, v ∈ {0, 1, 27, 28}), with the
 * program's rules: high-s signatures are refused. Null when it doesn't recover.
 */
export function recoverAddress(digest: Uint8Array, sig: Uint8Array): string | null {
  if (sig.length !== 65) return null;
  const v = sig[64] === 0 || sig[64] === 27 ? 0 : sig[64] === 1 || sig[64] === 28 ? 1 : -1;
  if (v < 0) return null;
  try {
    const s = secp256k1.Signature.fromCompact(sig.subarray(0, 64));
    if (s.hasHighS()) return null;
    const point = s.addRecoveryBit(v).recoverPublicKey(digest);
    return addressOfPublicKey(point.toRawBytes(false));
  } catch {
    return null;
  }
}

/** Sign a digest as a witness does (low s, v ∈ {27, 28}). Used by the demo fixtures. */
export function signDigest(privateKey: Uint8Array, digest: Uint8Array): Uint8Array {
  const s = secp256k1.sign(digest, privateKey, { lowS: true });
  const out = new Uint8Array(65);
  out.set(s.toCompactRawBytes(), 0);
  out[64] = 27 + (s.recovery ?? 0);
  return out;
}

export function witnessAddressOf(privateKey: Uint8Array): string {
  return addressOfPublicKey(secp256k1.getPublicKey(privateKey, false));
}

/** The statement a sighting's witness signed, rebuilt from the market's rule (as the program does). */
export function sightingStatement(rule: Pick<WebRuleView, "url" | "check">, s: SightingView, result: number): WebStatement {
  return { url: rule.url, check: rule.check, fetchedAt: s.fetched_at, httpStatus: s.http_status, contentSha256: s.content_sha256, extracted: s.extracted, result };
}

export interface SignatureCheck {
  witness: string;
  digest: string;
  /** Who the signature recovers to (null: it doesn't). */
  recovered: string | null;
  ok: boolean;
  /** The signer is one of the market's listed witnesses. */
  listed: boolean;
}

/** Recompute each sighting's digest and recover its signer, in the browser. */
export function verifySightings(rule: Pick<WebRuleView, "url" | "check" | "witnesses">, sightings: SightingView[], result: number): SignatureCheck[] {
  const listed = new Set(rule.witnesses.map((w) => w.toLowerCase()));
  return sightings.map((s) => {
    const digest = statementDigest(sightingStatement(rule, s, result));
    const recovered = s.signature ? recoverAddress(digest, hexToBytes(s.signature)) : null;
    const ok = recovered !== null && recovered.toLowerCase() === s.witness.toLowerCase();
    return { witness: s.witness, digest: bytesToHex(digest), recovered, ok, listed: listed.has(s.witness.toLowerCase()) };
  });
}

/** The result the claim's sightings signed, and the opposite one the challenge's signed. */
export function claimResults(e: EvidenceView): { claim: number; challenge: number } {
  const claim = e.claim === "holds" ? WEB_RESULT.holds : WEB_RESULT.does_not_hold;
  return { claim, challenge: claim === WEB_RESULT.holds ? WEB_RESULT.does_not_hold : WEB_RESULT.holds };
}

/** Is this a valid 0x witness address? */
export function isAddress(s: string): boolean {
  try {
    addressBytes(s);
    return true;
  } catch {
    return false;
  }
}

// ---------------------------------------------------------------- templates

export interface WebDraft {
  /** 1 to 3 sources, each with its own URL and check. */
  sources: SourceFields[];
  /** How many listed sources must each show the result: 1 = any one, sources.length = every one. */
  sourcesNeeded: number;
  mode: WebMode;
  maxAgeSecs: number;
  graceSecs: number;
  /** Unix seconds: readings fetched before this never count (0 = from creation). */
  observeAfter: number;
}

/** A JSON literal for a string ("BOS" → "\"BOS\""). */
const lit = (s: string) => JSON.stringify(s);

export type TemplateId = "espn" | "cricket" | "mlb" | "noaa" | "treasury" | "metar" | "ecb";

export interface EspnParams {
  sport: string;
  league: string;
  event: string;
  team: string;
}
export interface CricketParams {
  /** ESPN's numeric competition id (8044 is the Big Bash League). */
  league: string;
  event: string;
  /** ESPN's abbreviation for the team YES backs, exactly as ESPN writes it (IND). */
  team: string;
  /** A Test or other multi-day match: a longer grace period for the result to be read. */
  multiDay: boolean;
}
export interface MlbParams {
  gamePk: string;
  side: "home" | "away";
}
export interface NoaaParams {
  station: string;
  cmp: CmpName;
  /** Degrees Celsius, as typed ("30" or "-4.5"). */
  celsius: string;
}
export interface TreasuryParams {
  date: string;
  cmp: CmpName;
  /** Whole dollars and cents, as typed ("38000000000000"). */
  dollars: string;
}

export interface MetarParams {
  /** ICAO airport code, like EGLL. */
  icao: string;
  cmp: CmpName;
  /** Whole degrees Celsius, as typed ("12" or "-4"). */
  celsius: string;
}
export interface EcbParams {
  /** ISO currency code, like USD. */
  currency: string;
  /** The rate's day, YYYY-MM-DD (a TARGET business day). */
  date: string;
  cmp: CmpName;
  /** Units of the currency per euro, at most 4 decimals ("1.09"). */
  rate: string;
}

/** At most this many sources per market (state.rs: Rule::WebProof sources, max_len 3). */
export const MAX_SOURCES = 3;

/** A one-source draft. */
const one = (url: string, check: CheckJson) => ({ sources: [{ url, check }], sourcesNeeded: 1 });

/** Fixed point with `decimals` digits from a typed decimal ("-4.5", 1 → -45n); null if not a number or too precise. */
export function fixedPoint(text: string, decimals: number): bigint | null {
  const t = text.replace(/[,_\s]/g, "");
  const m = /^(-?)(\d*)(?:\.(\d*))?$/.exec(t);
  if (!m || (!m[2] && !m[3])) return null;
  const frac = m[3] ?? "";
  if (frac.length > decimals) return null;
  const v = BigInt(m[2] || "0") * 10n ** BigInt(decimals) + BigInt((frac + "0".repeat(decimals)).slice(0, decimals) || "0");
  return m[1] ? -v : v;
}

/** ESPN game summary: YES if `team` won, once ESPN marks the game completed. */
export function espnTemplate(p: EspnParams): WebDraft {
  const comps = "/header/competitions/0";
  return {
    ...one(`https://site.api.espn.com/apis/site/v2/sports/${p.sport.trim()}/${p.league.trim()}/summary?event=${p.event.trim()}`, {
      type: "json",
      guard: { select: { type: "pointer", pointer: `${comps}/status/type/completed` }, equals: "true" },
      select: { type: "find", array: `${comps}/competitors`, key: "/team/abbreviation", key_value: lit(p.team.trim().toUpperCase()), field: "/winner" },
      test: { type: "equals", value: "true" },
    }),
    mode: "final_result",
    maxAgeSecs: 300,
    graceSecs: 2 * 86_400,
    observeAfter: 0,
  };
}

/** Grace for a cricket result: two days after a one-day or T20 match starts, the program's maximum (seven days) after a Test's. */
export const CRICKET_GRACE_SECS = { short: 2 * 86_400, multiDay: 7 * 86_400 } as const;

/**
 * ESPN cricket match summary: YES if `team` is marked the winner once ESPN's
 * state for the match is "post". Cricket summaries have no `completed` field,
 * and ESPN writes a cricket winner as the string "true" (other sports use the
 * boolean), so the test compares with "\"true\"". A tie, draw, no result, an
 * abandoned or a postponed match marks no winner and settles NO.
 */
export function cricketTemplate(p: CricketParams): WebDraft {
  const comps = "/header/competitions/0";
  return {
    ...one(`https://site.api.espn.com/apis/site/v2/sports/cricket/${p.league.trim()}/summary?event=${p.event.trim()}`, {
      type: "json",
      guard: { select: { type: "pointer", pointer: `${comps}/status/type/state` }, equals: lit("post") },
      select: { type: "find", array: `${comps}/competitors`, key: "/team/abbreviation", key_value: lit(p.team.trim()), field: "/winner" },
      test: { type: "equals", value: lit("true") },
    }),
    mode: "final_result",
    maxAgeSecs: 300,
    graceSecs: p.multiDay ? CRICKET_GRACE_SECS.multiDay : CRICKET_GRACE_SECS.short,
    observeAfter: 0,
  };
}

/** What a soccer or cricket market's NO covers, in the same words as render.rs SOCCER_NO_NOTE / CRICKET_NO_NOTE. */
export const SOCCER_NO_NOTE = "A draw counts as NO: ESPN marks neither side the winner.";
export const CRICKET_NO_NOTE = "A tie, draw or no result counts as NO, and so does a postponed or abandoned match: ESPN marks neither side the winner.";

/** MLB Stats API schedule for one game: YES if the home (or away) team won, once the game is Final. */
export function mlbTemplate(p: MlbParams): WebDraft {
  const pk = p.gamePk.trim();
  const find = (field: string): SelectJson => ({ type: "find", array: "/dates/0/games", key: "/gamePk", key_value: pk, field });
  return {
    ...one(`https://statsapi.mlb.com/api/v1/schedule?sportId=1&gamePk=${pk}`, {
      type: "json",
      guard: { select: find("/status/abstractGameState"), equals: lit("Final") },
      select: find(`/teams/${p.side}/isWinner`),
      test: { type: "equals", value: "true" },
    }),
    mode: "final_result",
    maxAgeSecs: 300,
    graceSecs: 2 * 86_400,
    observeAfter: 0,
  };
}

/**
 * The same MLB game read from ESPN's summary, by side: YES if the home (or
 * away) team is marked the winner once ESPN marks the game completed. ESPN
 * numbers games its own way, so its event id is asked for separately. Checked
 * against ESPN's real summary shape (header.competitions[0].competitors[] with
 * homeAway "home"/"away" and winner true/false).
 */
export function espnMlbSideSource(p: { event: string; side: "home" | "away" }): SourceFields {
  const comps = "/header/competitions/0";
  return {
    url: `https://site.api.espn.com/apis/site/v2/sports/baseball/mlb/summary?event=${p.event.trim()}`,
    check: {
      type: "json",
      guard: { select: { type: "pointer", pointer: `${comps}/status/type/completed` }, equals: "true" },
      select: { type: "find", array: `${comps}/competitors`, key: "/homeAway", key_value: lit(p.side), field: "/winner" },
      test: { type: "equals", value: "true" },
    },
  };
}

/** NOAA station's latest observation: YES if the temperature reaches a threshold at some moment before close. */
export function noaaTemplate(p: NoaaParams): WebDraft {
  const v = fixedPoint(p.celsius, 1);
  return {
    ...one(`https://api.weather.gov/stations/${p.station.trim().toUpperCase()}/observations/latest`, {
      type: "json",
      guard: null,
      select: { type: "pointer", pointer: "/properties/temperature/value" },
      test: { type: "number", cmp: p.cmp, value: (v ?? 0n).toString(), decimals: 1, allow_string: false },
    }),
    mode: "before_deadline",
    maxAgeSecs: 300,
    graceSecs: 6 * 3_600,
    observeAfter: 0,
  };
}

/** US Treasury "debt to the penny" for one record date: YES if total public debt outstanding compares to an amount. */
export function treasuryTemplate(p: TreasuryParams): WebDraft {
  const v = fixedPoint(p.dollars, 2);
  return {
    ...one(`https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/debt_to_penny?filter=record_date:eq:${p.date}`, {
      type: "json",
      guard: { select: { type: "pointer", pointer: "/data/0/record_date" }, equals: lit(p.date) },
      select: { type: "pointer", pointer: "/data/0/tot_pub_debt_out_amt" },
      test: { type: "number", cmp: p.cmp, value: (v ?? 0n).toString(), decimals: 2, allow_string: true },
    }),
    mode: "final_result",
    maxAgeSecs: 300,
    graceSecs: 7 * 86_400,
    observeAfter: 0,
  };
}

/**
 * An airport's latest METAR report from the Aviation Weather Center (US National
 * Weather Service), anywhere in the world: YES if the temperature, in whole °C,
 * reaches a threshold at some moment before close. The answer is a JSON array
 * with the report first; `temp` is whole degrees Celsius.
 */
export function metarTemplate(p: MetarParams): WebDraft {
  const v = fixedPoint(p.celsius, 0);
  return {
    ...one(`https://aviationweather.gov/api/data/metar?ids=${p.icao.trim().toUpperCase()}&format=json`, {
      type: "json",
      guard: null,
      select: { type: "pointer", pointer: "/0/temp" },
      test: { type: "number", cmp: p.cmp, value: (v ?? 0n).toString(), decimals: 0, allow_string: false },
    }),
    mode: "before_deadline",
    maxAgeSecs: 300,
    graceSecs: 6 * 3_600,
    observeAfter: 0,
  };
}

/**
 * The European Central Bank's euro reference rate for one currency on one day:
 * YES if the rate (units of the currency per euro) compares to a level. The
 * guard checks the answer is that day's observation; before the ECB publishes
 * it (around 16:00 Frankfurt time), and on days it publishes none, there is no
 * reading at all. Trading closes, and readings count, from 16:00 Frankfurt time.
 */
export function ecbTemplate(p: EcbParams): WebDraft {
  const v = fixedPoint(p.rate, 4);
  const cur = p.currency.trim().toUpperCase();
  return {
    ...one(`https://data-api.ecb.europa.eu/service/data/EXR/D.${cur}.EUR.SP00.A?startPeriod=${p.date}&endPeriod=${p.date}&format=jsondata`, {
      type: "json",
      guard: { select: { type: "pointer", pointer: "/structure/dimensions/observation/0/values/0/id" }, equals: lit(p.date) },
      select: { type: "pointer", pointer: "/dataSets/0/series/0:0:0:0:0/observations/0/0" },
      test: { type: "number", cmp: p.cmp, value: (v ?? 0n).toString(), decimals: 4, allow_string: false },
    }),
    mode: "final_result",
    maxAgeSecs: 300,
    graceSecs: 3 * 86_400,
    observeAfter: validDate(p.date) ? ecbCloseTs(p.date) : 0,
  };
}

/** Same check, field by field (literals compared as text, numbers as integers). */
export function sameCheck(a: CheckJson, b: CheckJson): boolean {
  const norm = (c: CheckJson) => JSON.stringify(c, (k, v) => (k === "value" && (typeof v === "number" || typeof v === "string") && /^-?\d+$/.test(String(v)) ? `#${BigInt(v)}` : v));
  const keys = (c: CheckJson): CheckJson =>
    c.type === "text_contains"
      ? { type: c.type, text: c.text, marker: c.marker, visible: c.visible, case_insensitive: c.case_insensitive }
      : {
          type: "json",
          guard: c.guard ? { select: sel(c.guard.select), equals: c.guard.equals } : null,
          select: sel(c.select),
          test:
            c.test.type === "equals"
              ? { type: "equals", value: c.test.value }
              : c.test.type === "floor"
                ? { type: "floor", cmp: c.test.cmp, value: c.test.value }
                : { type: "number", cmp: c.test.cmp, value: c.test.value, decimals: c.test.decimals, allow_string: c.test.allow_string },
        };
  const sel = (s: SelectJson): SelectJson => (s.type === "pointer" ? { type: "pointer", pointer: s.pointer } : { type: "find", array: s.array, key: s.key, key_value: s.key_value, field: s.field });
  return norm(keys(a)) === norm(keys(b));
}

export interface Recognized {
  id: TemplateId;
  /**
   * A plain question, generated only when the rule is exactly one of the templates.
   * With the gateway's display names (MarketView.labels) it names the teams or the
   * station; without them, or with names that don't fit the template, it uses the ids.
   */
  headline: (when: string, labels?: MarketLabels | null) => string;
  /** What NO covers that a reader might not expect (a draw, a tie, no result), for soccer and cricket. */
  noNote?: string;
}

/** Fixed point as a decimal without trailing zeros: (300n, 1) → "30" (render::trim_decimal). */
export function trimDecimal(value: bigint, decimals: number): string {
  if (decimals === 0) return value.toString();
  const neg = value < 0n;
  const a = neg ? -value : value;
  const base = 10n ** BigInt(decimals);
  return trimZeros(`${neg ? "-" : ""}${a / base}.${(a % base).toString().padStart(decimals, "0")}`);
}

/** °C in fixed point as °F to a tenth, without trailing zeros (render::fahrenheit). */
export function fahrenheit(value: bigint, decimals: number): string {
  const c = Number(value) / 10 ** decimals;
  return trimZeros((Math.round((c * 1.8 + 32) * 10) / 10).toFixed(1));
}

export function trimZeros(s: string): string {
  return s.includes(".") ? s.replace(/0+$/, "").replace(/\.$/, "") : s;
}

const TEMP_WORDS: Record<CmpName, (t: string) => string> = {
  gte: (t) => `${t} or more`,
  gt: (t) => `more than ${t}`,
  lte: (t) => `${t} or less`,
  lt: (t) => `less than ${t}`,
  eq: (t) => `exactly ${t}`,
  ne: (t) => `anything but ${t}`,
};

/** A temperature test in both units: "30 °C (86 °F) or more" (render::temperature_words). */
export function temperatureWords(cmp: CmpName, tenths: bigint): string {
  return TEMP_WORDS[cmp](`${trimDecimal(tenths, 1)} °C (${fahrenheit(tenths, 1)} °F)`);
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** "2026-12-07" → "Dec 7" (render::short_date); null for anything else. */
export function shortDate(date: string | undefined | null): string | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date ?? "");
  if (!m) return null;
  const month = Number(m[2]);
  const day = Number(m[3]);
  if (month < 1 || month > 12 || day < 1 || day > 31) return null;
  return `${MONTHS[month - 1]} ${day}`;
}

/** "2026-12-13" → "13 Dec" (render::day_month, for cricket titles); null for anything else. */
export function dayMonth(date: string | undefined | null): string | null {
  const d = shortDate(date);
  return d ? d.split(" ").reverse().join(" ") : null;
}

/** "Will India beat Sri Lanka? (ODI, 13 Dec)" from labels, or null without both teams. */
function cricketHeadline(labels: MarketLabels | null | undefined): string | null {
  if (!labels?.yes_team || !labels.other_team) return null;
  const parts = [labels.match_class, dayMonth(labels.event_date)].filter(Boolean);
  return `Will ${labels.yes_team} beat ${labels.other_team}?${parts.length ? ` (${parts.join(", ")})` : ""}`;
}

/** Whole °C as whole °F: 12 → "54" (render::fahrenheit_whole). */
export function fahrenheitWhole(celsius: bigint): string {
  return String(Math.round(Number(celsius) * 1.8 + 32));
}

const METAR_VERB: Record<CmpName, string> = { gte: "reach", gt: "go above", lte: "drop to", lt: "drop below", eq: "read exactly", ne: "read anything but" };

/** A METAR temperature test as a verb phrase: "reach 12 °C (54 °F)" (render::metar_words). */
export function metarWords(cmp: CmpName, celsius: bigint): string {
  return `${METAR_VERB[cmp]} ${celsius} °C (${fahrenheitWhole(celsius)} °F)`;
}

/** A rate test in words (render::fx_cmp_words). */
export const FX_CMP_WORDS: Record<CmpName, string> = { gte: "at least", gt: "more than", lte: "at most", lt: "less than", eq: "exactly", ne: "anything but" };

/** "Will the Boston Celtics beat the New York Knicks (Dec 7)?" from labels, or null without both teams. */
function gameHeadline(labels: MarketLabels | null | undefined, article: string): string | null {
  if (!labels?.yes_team || !labels.other_team) return null;
  const d = shortDate(labels.event_date);
  return `Will ${article}${labels.yes_team} beat ${article}${labels.other_team}${d ? ` (${d})` : ""}?`;
}

function sameDraft(r: Pick<WebRuleView, "url" | "check" | "mode">, d: WebDraft): boolean {
  const s = d.sources[0];
  return r.url === s.url && r.mode === d.mode && sameCheck(r.check, s.check);
}

/**
 * When a rule's first source is exactly one of the templates (same URL, check
 * and mode), a plain-language headline for it. Anything else gets the generic title.
 */
export function recognize(r: Pick<WebRuleView, "url" | "check" | "mode">): Recognized | null {
  let u: URL;
  try {
    u = new URL(r.url);
  } catch {
    return null;
  }
  const c = r.check;
  if (u.host === "site.api.espn.com" && c.type === "json" && c.select.type === "find") {
    const m = /^\/apis\/site\/v2\/sports\/([^/]+)\/([^/]+)\/summary$/.exec(u.pathname);
    const event = u.searchParams.get("event");
    let team: string;
    try {
      team = JSON.parse(c.select.key_value);
    } catch {
      return null;
    }
    if (m && m[1] === "cricket") {
      // render::template_of: a numeric competition, a numeric event, the "post" guard and the string "true".
      if (event && /^\d+$/.test(m[2]) && /^\d+$/.test(event) && typeof team === "string" && team && team.length <= 16 && !/\s/.test(team) && sameDraft(r, cricketTemplate({ league: m[2], event, team, multiDay: false })))
        return { id: "cricket", noNote: CRICKET_NO_NOTE, headline: (_when, labels) => cricketHeadline(labels) ?? `Will ${team} win ESPN cricket match ${event}?` };
      return null;
    }
    if (m && event && typeof team === "string") {
      const p = { sport: m[1], league: m[2], event, team };
      if (sameDraft(r, espnTemplate(p)) && team === team.toUpperCase())
        return {
          id: "espn",
          noNote: p.sport === "soccer" ? SOCCER_NO_NOTE : undefined,
          // Soccer clubs go without "the" ("Will Arsenal beat Chelsea?").
          headline: (_when, labels) => gameHeadline(labels, p.sport === "soccer" ? "" : "the ") ?? `Will ${team} win ESPN ${p.league.toUpperCase()} game ${event}?`,
        };
    }
  }
  if (u.host === "statsapi.mlb.com" && c.type === "json" && c.select.type === "find") {
    const pk = u.searchParams.get("gamePk");
    for (const side of ["home", "away"] as const) {
      if (pk && sameDraft(r, mlbTemplate({ gamePk: pk, side }))) return { id: "mlb", headline: (_when, labels) => gameHeadline(labels, "the ") ?? `Will the ${side} team win MLB game ${pk}?` };
    }
  }
  if (u.host === "api.weather.gov" && c.type === "json" && c.test.type === "number") {
    const m = /^\/stations\/([^/]+)\/observations\/latest$/.exec(u.pathname);
    const t = c.test;
    if (m && sameDraft(r, noaaTemplate({ station: m[1], cmp: t.cmp, celsius: fmtScaled(BigInt(t.value), -1) }))) {
      return {
        id: "noaa",
        headline: (when, labels) =>
          labels?.station_name
            ? `Will ${labels.station_name} (${m[1]}) report ${temperatureWords(t.cmp, BigInt(t.value))} before ${when}?`
            : `Will weather station ${m[1]} report a temperature ${CMP_WORDS[t.cmp]} ${fmtScaled(BigInt(t.value), -1)} °C before ${when}?`,
      };
    }
  }
  if (u.host === "api.fiscaldata.treasury.gov" && c.type === "json" && c.test.type === "number") {
    const date = /^record_date:eq:(\d{4}-\d{2}-\d{2})$/.exec(u.searchParams.get("filter") ?? "")?.[1];
    const t = c.test;
    if (date && sameDraft(r, treasuryTemplate({ date, cmp: t.cmp, dollars: fmtScaled(BigInt(t.value), -2) }))) {
      const dollars = Number(BigInt(t.value) / 100n).toLocaleString("en-US");
      return { id: "treasury", headline: () => `Will US total public debt on ${date} be ${CMP_WORDS[t.cmp]} $${dollars}?` };
    }
  }
  if (u.host === "aviationweather.gov" && u.pathname === "/api/data/metar" && c.type === "json" && c.test.type === "number") {
    const icao = u.searchParams.get("ids") ?? "";
    const t = c.test;
    if (ICAO.test(icao) && /^-?\d+$/.test(String(t.value)) && sameDraft(r, metarTemplate({ icao, cmp: t.cmp, celsius: String(t.value) }))) {
      const v = BigInt(t.value);
      return { id: "metar", headline: (when, labels) => `Will it ${metarWords(t.cmp, v)} at ${labels?.station_name ?? airportName(icao) ?? `airport ${icao}`} by ${when}?` };
    }
  }
  if (u.host === "data-api.ecb.europa.eu" && c.type === "json" && c.test.type === "number") {
    const cur = /^\/service\/data\/EXR\/D\.([A-Z]{3})\.EUR\.SP00\.A$/.exec(u.pathname)?.[1];
    const date = u.searchParams.get("startPeriod") ?? "";
    const t = c.test;
    if (cur && validDate(date) && /^-?\d+$/.test(String(t.value)) && sameDraft(r, ecbTemplate({ currency: cur, date, cmp: t.cmp, rate: fmtScaled(BigInt(t.value), -4) }))) {
      const v = BigInt(t.value);
      return { id: "ecb", headline: () => `Will the euro be worth ${FX_CMP_WORDS[t.cmp]} ${fxAmount(cur, v)} on ${weekdayDayMonth(date)}? (ECB reference rate)` };
    }
  }
  return null;
}

// ---------------------------------------------------------------- validation (as create_market::validate)

const bytes = (s: string) => new TextEncoder().encode(s).length;
const pointerOk = (p: string) => p === "" || p.startsWith("/");

function selectProblem(sel: SelectJson, what: string): string | null {
  if (sel.type === "pointer") return pointerOk(sel.pointer) && bytes(sel.pointer) <= 96 ? null : `${what}: a pointer is empty or starts with /, at most 96 bytes.`;
  if (!pointerOk(sel.array) || bytes(sel.array) > 96) return `${what}: the list pointer is empty or starts with /, at most 96 bytes.`;
  if (!pointerOk(sel.field) || bytes(sel.field) > 96) return `${what}: the field pointer is empty or starts with /, at most 96 bytes.`;
  if (!sel.key.startsWith("/") || bytes(sel.key) > 64) return `${what}: the key pointer starts with /, at most 64 bytes.`;
  if (!sel.key_value || bytes(sel.key_value) > 64) return `${what}: the key value is a JSON literal of 1 to 64 bytes.`;
  return null;
}

/** Why the program would refuse one listed source (create_market::validate_source), or null. */
export function sourceProblem(src: SourceFields, mode: WebMode): string | null {
  if (!src.url || bytes(src.url) > 200 || /\s/.test(src.url) || urlHost(src.url) === null) return "The URL must be https, without spaces, at most 200 bytes.";
  const c = src.check;
  if (c.type === "text_contains") {
    if (!c.text.trim() || bytes(c.text) > 96) return "The text to find is 1 to 96 bytes.";
    if (!c.marker.trim() || bytes(c.marker) > 64) return "The marker (text that must be on the page for it to count) is 1 to 64 bytes.";
  } else {
    const p = selectProblem(c.select, "Value");
    if (p) return p;
    if (c.test.type === "equals" && (!c.test.value || bytes(c.test.value) > 96)) return "The value to compare is a JSON literal of 1 to 96 bytes.";
    if (c.test.type === "number") {
      if (!Number.isInteger(c.test.decimals) || c.test.decimals < 0 || c.test.decimals > 18) return "Decimals are 0 to 18.";
      try {
        const v = BigInt(c.test.value);
        if (v < -(2n ** 63n) || v >= 2n ** 63n) return "The number is out of range.";
      } catch {
        return "The number to compare is an integer in fixed point.";
      }
    }
    if (c.guard) {
      const g = selectProblem(c.guard.select, "Guard");
      if (g) return g;
      if (!c.guard.equals || bytes(c.guard.equals) > 64) return "The guard's value is a JSON literal of 1 to 64 bytes.";
    } else if (mode === "final_result") return "A final-result rule needs a guard: the page must say when its record is final.";
  }
  return null;
}

/** Why the program would refuse this web-proof rule, or null when it is valid. */
export function webRuleProblem(
  r: { sources: SourceFields[]; sourcesNeeded: number; witnesses: string[]; threshold: number; maxAgeSecs: number; graceSecs: number; mode: WebMode; observeAfter?: number },
  closeTs?: number,
): string | null {
  const count = r.sources.length;
  if (count < 1 || count > MAX_SOURCES) return `List 1 to ${MAX_SOURCES} sources.`;
  if (!Number.isInteger(r.sourcesNeeded) || r.sourcesNeeded < 1 || r.sourcesNeeded > count) return "How many sources must agree is between 1 and the number of sources.";
  for (let i = 0; i < count; i++) {
    const problem = sourceProblem(r.sources[i], r.mode);
    if (problem) return count > 1 ? `Source ${i + 1}: ${problem}` : problem;
    for (let j = 0; j < i; j++) {
      if (r.sources[j].url === r.sources[i].url && sameCheck(r.sources[j].check, r.sources[i].check)) return `Source ${i + 1} is the same as source ${j + 1}.`;
    }
  }
  if (r.graceSecs < 60 || r.graceSecs > 604_800) return "The grace period is 1 minute to 7 days.";
  if (r.maxAgeSecs < 30 || r.maxAgeSecs > 600) return "Readings must be posted 30 to 600 seconds after their fetch.";
  if (r.graceSecs < r.maxAgeSecs) return "The grace period can't be shorter than the posting delay.";
  const observeAfter = r.observeAfter ?? 0;
  if (!Number.isSafeInteger(observeAfter) || observeAfter < 0) return "The earliest final time must be a valid date (or none).";
  if (closeTs !== undefined && observeAfter > closeTs + r.graceSecs) return "The earliest final time must come before the end of the grace period after close.";
  // create_market::validate: a final-result market stops trading at observe_after,
  // and a before-deadline NO needs a real window to be posted in.
  if (r.mode === "final_result" && observeAfter === 0) return "Set the earliest time a final result can appear (trading stops then).";
  if (r.mode === "before_deadline" && r.graceSecs < r.maxAgeSecs + MIN_NO_WINDOW_SECS) {
    return `For a before-deadline market the grace period must be at least ${MIN_NO_WINDOW_SECS / 60} minutes longer than the posting delay, so a NO can be posted.`;
  }
  const n = r.witnesses.length;
  if (n < 1 || n > MAX_WITNESSES) return "Pick 1 to 5 witnesses.";
  if (new Set(r.witnesses.map((w) => w.toLowerCase())).size !== n) return "A witness is listed twice.";
  if (!r.witnesses.every(isAddress)) return "A witness address is not 20 bytes of hex.";
  const valid = validThresholds(n);
  if (!valid.includes(r.threshold)) {
    return `With ${n} witnesses, ${valid.length > 1 ? `${valid[0]} to ${valid[valid.length - 1]}` : valid[0]} must sign: n ≥ 3f + 1 for the f = n − k faulty witnesses it tolerates, and at most ${MAX_THRESHOLD} signatures per claim.`;
  }
  return null;
}

/** A JSON literal given as a JSON value or as its text (view::check_from_json's rule). */
function literal(v: unknown, what: string): string {
  if (typeof v === "string") return v;
  if (v === undefined || v === null) throw new Error(`${what} is required`);
  return JSON.stringify(v);
}

function selectOf(v: unknown, what: string): SelectJson {
  const o = (v ?? {}) as Record<string, unknown>;
  if (o.type === "pointer") return { type: "pointer", pointer: String(o.pointer ?? "") };
  if (o.type === "find") {
    if (typeof o.key !== "string") throw new Error(`${what}.key is required`);
    return { type: "find", array: String(o.array ?? ""), key: o.key, key_value: literal(o.key_value, `${what}.key_value`), field: String(o.field ?? "") };
  }
  throw new Error(`${what}.type must be pointer or find`);
}

/** Parse a check in the API's JSON shape (the advanced editor), as view::check_from_json does. */
export function parseCheck(v: unknown): CheckJson {
  const c = (v ?? {}) as Record<string, unknown>;
  if (c.type === "text_contains") {
    if (typeof c.text !== "string") throw new Error("check.text is required");
    if (typeof c.marker !== "string") throw new Error("check.marker (text that must be on the page for it to count) is required");
    return { type: "text_contains", text: c.text, marker: c.marker, visible: c.visible === undefined ? true : !!c.visible, case_insensitive: !!c.case_insensitive };
  }
  if (c.type === "json") {
    const g = c.guard as Record<string, unknown> | null | undefined;
    const t = (c.test ?? {}) as Record<string, unknown>;
    let test: TestJson;
    if (t.type === "equals") test = { type: "equals", value: literal(t.value, "check.test.value") };
    else if (t.type === "number") {
      const cmp = String(t.cmp ?? "gte") as CmpName;
      if (!(cmp in CMP_SYMBOL)) throw new Error(`unknown cmp ${cmp}`);
      const value = t.value;
      if (!(typeof value === "number" && Number.isInteger(value)) && !(typeof value === "string" && /^-?\d+$/.test(value)))
        throw new Error("check.test.value must be an integer (fixed point with decimals)");
      test = { type: "number", cmp, value, decimals: Number(t.decimals ?? 0), allow_string: !!t.allow_string };
    } else if (t.type === "floor") {
      const cmp = String(t.cmp ?? "gte") as CmpName;
      if (!(cmp in CMP_SYMBOL)) throw new Error(`unknown cmp ${cmp}`);
      const value = t.value;
      if (!(typeof value === "number" && Number.isInteger(value)) && !(typeof value === "string" && /^-?\d+$/.test(value))) throw new Error("check.test.value must be an integer");
      test = { type: "floor", cmp, value };
    } else throw new Error("check.test.type must be equals, number or floor");
    return {
      type: "json",
      guard: g ? { select: selectOf(g.select, "check.guard.select"), equals: literal(g.equals, "check.guard.equals") } : null,
      select: selectOf(c.select, "check.select"),
      test,
    };
  }
  throw new Error("check.type must be text_contains or json");
}

/**
 * A template's draft with the earliest-final time the form picked (`finalTs`),
 * which the template itself leaves at 0. What the form submits, and what the
 * advanced editor must start from.
 */
export function withEarliestFinal(d: WebDraft, finalTs: number | null): WebDraft {
  return { ...d, observeAfter: finalTs !== null && Number.isFinite(finalTs) ? finalTs : 0 };
}

/**
 * The advanced editor's document: everything about a web rule except its
 * witnesses. One source as url + check; several as sources[] + sources_needed
 * (the gateway's /v1/tx/create-market accepts both).
 */
export function draftToJson(d: WebDraft): string {
  const timing = { mode: d.mode, max_age_secs: d.maxAgeSecs, grace_secs: d.graceSecs, observe_after: d.observeAfter };
  if (d.sources.length === 1) return JSON.stringify({ url: d.sources[0].url, ...timing, check: d.sources[0].check }, null, 2);
  return JSON.stringify({ ...timing, sources: d.sources.map((x) => ({ url: x.url, check: x.check })), sources_needed: d.sourcesNeeded }, null, 2);
}

/** One source in the API's JSON shape: { url, check }. */
export function sourceFromJson(v: unknown, what = "source"): SourceFields {
  const o = (v ?? {}) as Record<string, unknown>;
  if (typeof o.url !== "string") throw new Error(`${what}.url is required`);
  return { url: o.url.trim(), check: parseCheck(o.check) };
}

export function draftFromJson(text: string): WebDraft {
  const o = JSON.parse(text) as Record<string, unknown>;
  const mode = (o.mode ?? "final_result") as WebMode;
  if (mode !== "final_result" && mode !== "before_deadline") throw new Error("mode must be final_result or before_deadline");
  const observeAfter = Number(o.observe_after ?? 0);
  if (!Number.isSafeInteger(observeAfter) || observeAfter < 0) throw new Error("observe_after is a unix time in seconds (0 = from creation)");
  let sources: SourceFields[];
  if (Array.isArray(o.sources)) {
    if (o.sources.length < 1 || o.sources.length > MAX_SOURCES) throw new Error(`sources: 1 to ${MAX_SOURCES}`);
    sources = o.sources.map((x, i) => sourceFromJson(x, `sources[${i}]`));
  } else {
    if (typeof o.url !== "string") throw new Error("url is required (or sources: [{url, check}, ...])");
    sources = [{ url: o.url.trim(), check: parseCheck(o.check) }];
  }
  const sourcesNeeded = Number(o.sources_needed ?? sources.length);
  if (!Number.isInteger(sourcesNeeded) || sourcesNeeded < 1 || sourcesNeeded > sources.length) throw new Error("sources_needed is between 1 and the number of sources");
  return { sources, sourcesNeeded, mode, maxAgeSecs: Number(o.max_age_secs ?? 300), graceSecs: Number(o.grace_secs ?? 86_400), observeAfter };
}

// ---------------------------------------------------------------- how it settles, by example

export interface SettleExample {
  outcome: "yes" | "no" | "invalid";
  title: string;
  body: string;
}

const cap = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);

/**
 * Three short cases (YES, NO, INVALID) written from the market's own rule:
 * template-aware where the rule is exactly one of the templates, generic
 * otherwise. Illustrations only; the rule itself is what the program checks.
 */
export function settleExamples(r: WebRuleView, closeTs: number, invalid?: Pick<InvalidTerms, "terms">): SettleExample[] {
  const n = r.witnesses.length;
  const k = r.threshold;
  const f = faultTolerance(n, k);
  const c = challengeThreshold(n, k);
  const when = fmtTimeUtc(closeTs);
  const grace = fmtDuration(r.grace_secs);
  const after = r.observe_after ? `, fetched after ${fmtTimeUtc(r.observe_after)}` : "";
  const sources = ruleSources(r);
  const first = sources[0];
  const count = sources.length;
  const need = sourcesNeeded(r);
  const known = recognize({ url: first.url, check: first.check, mode: r.mode });
  let yesCase: string;
  let noCase: string;
  const c0 = first.check;
  if (known?.id === "espn" && c0.type === "json" && c0.select.type === "find") {
    const team = JSON.parse(c0.select.key_value) as string;
    yesCase = `ESPN marks the game completed with ${team} as the winner`;
    noCase = `ESPN marks the game completed and ${team} is not the winner${known.noNote ? " (a draw included)" : ""}`;
  } else if (known?.id === "cricket" && c0.type === "json" && c0.select.type === "find") {
    const team = JSON.parse(c0.select.key_value) as string;
    yesCase = `ESPN marks the match finished with ${team} as the winner`;
    noCase = `ESPN marks the match finished and ${team} is not the winner: a loss, a tie, a draw, no result, or a postponed or abandoned match`;
  } else if (known?.id === "mlb" && c0.type === "json" && c0.select.type === "find") {
    const side = c0.select.field.includes("/away/") ? "away" : "home";
    yesCase = `MLB lists the game as Final with the ${side} team as the winner`;
    noCase = `MLB lists the game as Final and the ${side} team did not win`;
  } else if (known?.id === "noaa" && c0.type === "json" && c0.test.type === "number") {
    const t = `${CMP_WORDS[c0.test.cmp]} ${fmtScaled(BigInt(c0.test.value), -1)} °C`;
    yesCase = `a reading fetched before ${when} shows a temperature ${t}`;
    noCase = `readings fetched after ${when} show it never got there (not ${t})`;
  } else if (known?.id === "treasury" && c0.type === "json" && c0.test.type === "number") {
    const t = `${CMP_WORDS[c0.test.cmp]} $${Number(BigInt(c0.test.value) / 100n).toLocaleString("en-US")}`;
    yesCase = `the Treasury publishes that day's total public debt ${t}`;
    noCase = `the Treasury publishes that day's figure and it is not ${t}`;
  } else if (known?.id === "metar" && c0.type === "json" && c0.test.type === "number") {
    const v = BigInt(c0.test.value);
    const t = `${CMP_WORDS[c0.test.cmp]} ${v} °C (${fahrenheitWhole(v)} °F)`;
    yesCase = `an airport report fetched before ${when} shows a temperature ${t}`;
    noCase = `readings fetched after ${when} show it never got there (not ${t})`;
  } else if (known?.id === "ecb" && c0.type === "json" && c0.test.type === "number") {
    const cur = /EXR\/D\.([A-Z]{3})\./.exec(first.url)?.[1] ?? "";
    const t = `${FX_CMP_WORDS[c0.test.cmp]} ${fxAmount(cur, BigInt(c0.test.value))}`;
    yesCase = `the ECB publishes that day's euro reference rate and it is ${t}`;
    noCase = `the ECB publishes that day's rate and it is not ${t}`;
  } else {
    yesCase = r.mode === "before_deadline" ? `a reading fetched before ${when} shows that ${first.check_text}` : `the final record shows that ${first.check_text}`;
    noCase = r.mode === "before_deadline" ? `readings fetched after ${when} show it did not hold` : "the final record shows it did not hold";
  }
  // With several sources, each source that counts carries its own k readings.
  const agree =
    count === 1
      ? ""
      : need === count
        ? ` The same on each of the ${count} sources, each with its own readings.`
        : need === 1
          ? ` Any one of the ${count} sources is enough.`
          : ` The same on ${need} of the ${count} sources, each with its own readings.`;
  const others = `${c} witness${c === 1 ? "" : "es"}`;
  const anySource = count === 1 ? "" : " on any listed source";
  // web::challenge_window: a final result is challenged by readings from around the
  // claim; a before-deadline NO by readings that it held before close; a
  // before-deadline YES can't be challenged.
  const sinceAfter = r.observe_after ? ` (and after ${fmtTimeUtc(r.observe_after)})` : "";
  const yesGuard =
    r.mode === "before_deadline"
      ? " Nothing seen later or on another source can undo it."
      : ` No ${others} saw the opposite${anySource} from 60 seconds before that reading until 60 seconds after the claim was posted${sinceAfter}.`;
  const noGuard =
    r.mode === "before_deadline"
      ? ` No ${others} saw the check hold${anySource} before ${when}${sinceAfter}.`
      : ` No ${others} saw the opposite${anySource} from 60 seconds before that reading until 60 seconds after the claim was posted${sinceAfter}.`;
  const hosts = [...new Set(sources.map((x) => x.host))];
  const down =
    count === 1
      ? `${hostOf(first.url)} is down or changes its page shape until ${grace} after close, so ${k} readable readings never arrive`
      : `Too few of the sources (${hosts.join(", ")}) can be read until ${grace} after close, so ${need === count ? "not every one" : `fewer than ${need}`} of them gets ${k} readable readings`;
  return [
    {
      outcome: "yes",
      title: "Settles YES",
      body: `${cap(yesCase)}. ${k} of the ${n} witnesses sign that reading${after}; anyone posts it.${yesGuard}${agree}`,
    },
    {
      outcome: "no",
      title: "Settles NO",
      body: `${cap(noCase)}. ${k} of the ${n} witnesses sign that the check did not hold${after}; anyone posts it.${noGuard}${agree}`,
    },
    {
      outcome: "invalid",
      title: "Settles INVALID",
      body: `${down}. Or, after a claim, ${others} sign the opposite reading${anySource} ${
        r.mode === "before_deadline"
          ? `against a NO: the check held before ${when} (a YES can't be challenged)`
          : "from around the claim's readings"
      }${f === 0 ? " (every witness must sign, so one dissent is enough)" : ""}. ${
        // What INVALID pays depends on when the market opened (invalid.ts): the averaged closing price, or half.
        invalid?.terms === "closing_average"
          ? "Nobody wins: each YES token then pays the market's averaged closing price and each NO token the rest."
          : "Every YES and NO token then pays 0.50."
      }`,
    },
  ];
}
