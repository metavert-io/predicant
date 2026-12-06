/**
 * Witness payoff on screen: the market page's "backed by" line, and the
 * Witnesses page's per-witness figures (table on wide screens, cards on phones).
 * The pieces below take their data as props so they render the same from any
 * source (and in tests); the hooks that load it sit at the bottom.
 */
import { ArrowRight } from "@phosphor-icons/react";
import { ReactNode } from "react";
import { Link } from "react-router";
import { CASH } from "../lib/cash";
import { useLoad } from "../lib/data";
import { duration } from "../lib/format";
import { marketBacking, MarketBacking, PayoffSummary, ratioWords, summarise, WitnessState } from "../lib/payoff";
import type { MarketView, WitnessBoardView, WitnessView } from "../lib/types";
import { solPriceFrom } from "../lib/warnings";
import { CopyButton } from "./CodeBlock";
import { ExplorerLink, Hint } from "./bits";
import { fmtDate, UTC } from "../lib/time";
import { useTimeZone } from "../lib/timezone";

/** Dollars, rounded to what matters: "$0.75", "$12.50", "$1,880". */
export function dollars(n: number): string {
  const big = Math.abs(n) >= 100;
  return `$${n.toLocaleString("en-US", { minimumFractionDigits: big ? 0 : 2, maximumFractionDigits: big ? 0 : 2 })}`;
}

/** SOL with up to two decimals: "12.5". */
export function solText(sol: number): string {
  return sol.toLocaleString("en-US", { maximumFractionDigits: 2 });
}

/** A ratio as a percentage: "1.3%", "18%", "under 0.1%". */
export function percent(r: number): string {
  const p = r * 100;
  if (p > 0 && p < 0.1) return "under 0.1%";
  return `${p.toLocaleString("en-US", { maximumFractionDigits: p < 10 ? 1 : 0 })}%`;
}

/** The day in the viewer's zone, with its year: "Dec 9 2026". */
function shortDay(ts: number, zone: string): string {
  return fmtDate(ts, zone, { year: "always" });
}

// ------------------------------------------------------------------ market page

/**
 * "Backed by 4 witnesses with 11.5 SOL (≈ $1,634) staked." and "The 3 needed to
 * settle it hold at least 6.5 SOL (≈ $923), ≈ 45% of the money in it now."
 */
export function backingWords(b: MarketBacking): { lead: string; quorum: string | null; missing: string | null } {
  const n = b.registered;
  const sol = (x: number, u: number | null) => `${solText(x)} SOL${u != null ? ` (≈ ${dollars(u)})` : ""}`;
  const lead = n ? `Backed by ${n} witness${n === 1 ? "" : "es"} with ${sol(b.stakeSol, b.stakeUsd)} staked` : "None of its witnesses is still registered, so no stake backs it";
  const gone = b.listed - b.registered;
  const missing = gone > 0 && n > 0 ? `${gone} of the ${b.listed} listed ${gone === 1 ? "is" : "are"} no longer registered` : null;
  let quorum: string | null = null;
  if (n) {
    const of = b.capUsd != null ? `what this market can hold (${dollars(b.capUsd)})` : undefined;
    const ratio = b.ratio != null ? `, ${ratioWords(b.ratio, of)}` : "";
    quorum =
      b.threshold >= b.listed
        ? `${b.listed === 1 ? "Its one witness" : b.listed === 2 ? "Both" : `All ${b.listed}`} must sign to settle it${ratio ? `; that stake is${ratio.slice(1)}` : ""}.`
        : `The ${b.threshold} needed to settle it hold at least ${sol(b.quorumSol, b.quorumUsd)}${ratio}.`;
  }
  return { lead, quorum, missing };
}

/** A web market's line, from data already loaded. */
export function BackingLine({ m, registry, solUsd }: { m: MarketView; registry: WitnessView[]; solUsd: number | null }) {
  const b = marketBacking(m, registry, solUsd);
  if (!b) return null;
  const w = backingWords(b);
  return (
    <span className="block text-[15px] leading-relaxed" data-testid="backing-line">
      <span className="text-ink">{w.lead}</span>
      {w.missing && <span className="text-soft"> ({w.missing})</span>}.{" "}
      {w.quorum && <span className="text-soft">{w.quorum} </span>}
      <Link to="/witnesses" className="link inline-flex items-center gap-1 text-[14px]">
        What witnesses earn and risk <ArrowRight size={13} aria-hidden />
      </Link>
    </span>
  );
}

/** Price markets: their witnesses only check volume and the opening price; no stake figure. */
export function PriceWitnessNote({ m }: { m: MarketView }) {
  const done = m.opened !== false;
  return (
    <span className="block text-[15px] leading-relaxed text-soft" data-testid="price-witness-note">
      Its witnesses {done ? "checked" : "check"} trading volume and the opening price {done ? "before trading" : "before trading starts"}; Pyth's price decides the result.{" "}
      <Link to="/witnesses" className="link inline-flex items-center gap-1 text-[14px]">
        About witnesses <ArrowRight size={13} aria-hidden />
      </Link>
    </span>
  );
}

/** Loads the registry and SOL price, then shows a web market's line (open markets only). */
export function MarketBackingLine({ m }: { m: MarketView }) {
  const lists = m.rule_kind === "web_proof" && m.status !== "settled" && ((m.rule.witnesses as string[] | undefined) ?? []).length > 0;
  const registry = useLoad(lists ? (s) => s.witnesses() : null, [lists], { refreshMs: 120_000 });
  const feeds = useLoad(lists ? (s) => s.feeds() : null, [lists], { refreshMs: 120_000 });
  if (!lists) return null;
  if (!registry.data) return <span className="block text-[14px] text-muted">Reading the witnesses' stake…</span>;
  return <BackingLine m={m} registry={registry.data} solUsd={solPriceFrom(feeds.data)} />;
}

// ------------------------------------------------------------------ witnesses page

export const STATE_LABEL: Record<WitnessState, string> = { active: "Active", unbonding: "Unbonding", slashed: "Slashed" };
const STATE_COLOR: Record<WitnessState, string> = { active: "var(--yes)", unbonding: "var(--p-accent)", slashed: "var(--no)" };

export function StateLabel({ state, extra }: { state: WitnessState; extra?: string }) {
  return (
    <span className="inline-flex items-center gap-1.5 text-[14px] font-medium" style={{ color: STATE_COLOR[state] }}>
      <span className="h-1.5 w-1.5 shrink-0 rounded-full" style={{ background: STATE_COLOR[state] }} aria-hidden />
      {STATE_LABEL[state]}
      {extra && <span className="font-normal">{extra}</span>}
    </span>
  );
}

const NEEDS_GATEWAY = "Needs the gateway";

/** What each figure reads as, for a table cell or a phone card. */
export interface PayoffCells {
  stake: string;
  stakeUsd: string | null;
  earned: string;
  earnedSub: string | null;
  ret: string;
  retSub: string | null;
  backing: string;
  backingSub: string | null;
  locked: string;
  lockedSub: string | null;
}

export function payoffCells(s: PayoffSummary, zone: string = UTC): PayoffCells {
  const unknownEarnings = s.earnedUsd == null;
  const earned = unknownEarnings ? NEEDS_GATEWAY : dollars(s.earnedUsd!);
  const readings = s.paidReadings;
  const earnedSub = unknownEarnings
    ? null
    : `${readings ?? 0} paid reading${readings === 1 ? "" : "s"}${s.earnedOtherTokens ? `, plus ${s.earnedOtherTokens} other token${s.earnedOtherTokens === 1 ? "" : "s"}` : ""}`;
  let ret: string;
  let retSub: string | null = null;
  if (s.state === "slashed" || s.stakeSol === 0) ret = "–";
  else if (unknownEarnings) ret = NEEDS_GATEWAY;
  else if (s.returnOnStake == null) ret = "Needs the SOL price";
  else {
    ret = `${percent(s.returnOnStake)} so far`;
    retSub = s.annualised != null ? `≈ ${percent(s.annualised)} a year${s.age?.estimated ? " (age estimated)" : ""}` : s.age ? `Registered ${duration(s.age.secs)} ago: too soon to annualise` : null;
  }
  const backing = s.backingMarkets ? `${s.backingMarkets} market${s.backingMarkets === 1 ? "" : "s"}` : "None";
  const web = s.backingMarkets - s.backingPriceMarkets;
  const backingSub = !s.backingMarkets ? null : !s.backingPriceMarkets ? `${dollars(s.atStakeUsd)} in them` : web ? `${dollars(s.atStakeUsd)} in the ${web} web one${web === 1 ? "" : "s"}` : "Price markets: opening checks only";
  let locked = "–";
  let lockedSub: string | null = null;
  if (s.lockedUntil != null) {
    locked = shortDay(s.lockedUntil, zone);
    lockedSub = s.state === "unbonding" ? "Unlocks then" : "Earliest, if it unbonds today";
  } else if (s.state === "slashed") {
    lockedSub = "Stake taken";
  }
  return {
    stake: `${solText(s.stakeSol)} SOL`,
    stakeUsd: s.stakeUsd != null ? `≈ ${dollars(s.stakeUsd)}` : null,
    earned,
    earnedSub,
    ret,
    retSub,
    backing,
    backingSub,
    locked,
    lockedSub,
  };
}

function Two({ main, sub, muted }: { main: ReactNode; sub: ReactNode | null; muted?: boolean }) {
  return (
    <>
      <span className={`num block ${muted ? "text-muted" : ""}`}>{main}</span>
      {sub && <span className="block text-[13px] text-muted">{sub}</span>}
    </>
  );
}

function Identity({ w }: { w: WitnessView }) {
  return (
    <>
      <span className="block font-medium">{w.name || "Unnamed"}</span>
      <span className="flex items-center text-[13px] text-muted">
        <span className="num" title={w.address}>
          {w.address.slice(0, 8)}…{w.address.slice(-4)}
        </span>
        <CopyButton text={w.address} label={`${w.name || "witness"} address`} />
        <span className="ml-1">
          <ExplorerLink id={w.account}>account</ExplorerLink>
        </span>
      </span>
    </>
  );
}

export interface BoardCtx {
  slot: number;
  nowSecs: number;
}

function rows(board: WitnessBoardView, ctx: BoardCtx, zone: string) {
  return board.witnesses.map((w) => {
    const s = summarise(w, { slot: ctx.slot || board.slot, nowSecs: ctx.nowSecs, solUsd: board.sol_usd });
    return { w, s, c: payoffCells(s, zone) };
  });
}

/** Wide screens: one row per witness. */
export function PayoffTable({ board, ctx }: { board: WitnessBoardView; ctx: BoardCtx }) {
  const { zone } = useTimeZone();
  return (
    <table className="w-full text-left text-[15px]">
      <thead>
        <tr className="text-[13px] text-muted">
          <th className="px-3 pb-2 font-medium">Witness</th>
          <th className="px-3 pb-2 text-right font-medium">Stake</th>
          <th className="px-3 pb-2 text-right font-medium">
            Earned
            <Hint>Witness fees paid to its operator so far, at $1 per {CASH}. A market pays each witness it lists once at most.</Hint>
          </th>
          <th className="px-3 pb-2 text-right font-medium">
            Return on stake
            <Hint>
              Earned divided by the stake's value at today's SOL price. The yearly figure scales that by how long it has been registered: a rough guide, shown after its
              first week.
            </Hint>
          </th>
          <th className="px-3 pb-2 text-right font-medium">
            Backing now
            <Hint>Markets not settled yet that list it, and the money in the web ones. A price market lists witnesses only for its opening checks; Pyth decides its result.</Hint>
          </th>
          <th className="px-3 pb-2 font-medium">
            Locked until
            <Hint>When its stake could come out: 7 days after unbonding, and not before the last market that lists it is done.</Hint>
          </th>
          <th className="px-3 pb-2 font-medium">Status</th>
        </tr>
      </thead>
      <tbody>
        {rows(board, ctx, zone).map(({ w, s, c }) => (
          <tr key={w.address} className="border-t border-line align-top" data-testid="witness-row">
            <td className="px-3 py-3">
              <Identity w={w} />
            </td>
            <td className="px-3 py-3 text-right">
              <Two main={c.stake} sub={c.stakeUsd} />
            </td>
            <td className="px-3 py-3 text-right">
              <Two main={c.earned} sub={c.earnedSub} muted={s.earnedUsd == null} />
            </td>
            <td className="px-3 py-3 text-right">
              <Two main={c.ret} sub={c.retSub} muted={s.returnOnStake == null} />
            </td>
            <td className="px-3 py-3 text-right">
              <Two main={c.backing} sub={c.backingSub} />
            </td>
            <td className="px-3 py-3">
              <Two main={c.locked} sub={c.lockedSub} />
            </td>
            <td className="px-3 py-3">
              <StateLabel state={s.state} />
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function CardFact({ k, main, sub, muted }: { k: string; main: string; sub: string | null; muted?: boolean }) {
  return (
    <div className="min-w-0">
      <dt className="text-[13px] text-muted">{k}</dt>
      <dd className="m-0">
        <Two main={main} sub={sub} muted={muted} />
      </dd>
    </div>
  );
}

/** Phones: one card per witness. */
export function PayoffCards({ board, ctx }: { board: WitnessBoardView; ctx: BoardCtx }) {
  const { zone } = useTimeZone();
  return (
    <ul className="grid list-none gap-3 p-0">
      {rows(board, ctx, zone).map(({ w, s, c }) => (
        <li key={w.address} className="card p-4" data-testid="witness-card">
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0">
              <Identity w={w} />
            </div>
            <StateLabel state={s.state} />
          </div>
          <dl className="mt-3 grid grid-cols-2 gap-x-4 gap-y-3 border-t border-line pt-3 text-[15px]">
            <CardFact k="Stake" main={c.stake} sub={c.stakeUsd} />
            <CardFact k="Earned" main={c.earned} sub={c.earnedSub} muted={s.earnedUsd == null} />
            <CardFact k="Return on stake" main={c.ret} sub={c.retSub} muted={s.returnOnStake == null} />
            <CardFact k="Backing now" main={c.backing} sub={c.backingSub} />
            <CardFact k="Locked until" main={c.locked} sub={c.lockedSub} />
          </dl>
        </li>
      ))}
    </ul>
  );
}
