import { DownloadSimple, Gavel, Scales, ShieldCheck, UploadSimple } from "@phosphor-icons/react";
import { ReactNode, useRef, useState } from "react";
import { hexToBytes } from "../lib/eventspec";
import { useLoad, useSlot } from "../lib/data";
import { isTied, stakePayouts } from "../lib/payouts";
import { cents, duration, fmtScaled, parseAmount, relative, shares as fmtShares, slotsToSeconds, usd, utcDate } from "../lib/format";
import { feedName, sourceLine, tokenAmount } from "../lib/render";
import type { MarketView, PortfolioView } from "../lib/types";
import { Choice, downloadVote, loadVote, parseVoteFile, saveVote, sealVote, SealedVote } from "../lib/votes";
import { ExplorerLink, Hint, SlotCountdown } from "./bits";
import { useDialog } from "./Dialog";
import { FinalityTimer, useTx } from "./tx";

const OUT_COLOR: Record<string, string> = { yes: "var(--yes)", no: "var(--no)", invalid: "var(--p-accent)", none: "var(--p-muted)" };

function Row({ k, children }: { k: string; children: ReactNode }) {
  return (
    <div className="grid gap-1 border-t border-line py-3 sm:grid-cols-[180px_1fr] sm:gap-6">
      <dt className="text-[14px] text-muted">{k}</dt>
      <dd className="m-0 text-[16px] leading-relaxed">{children}</dd>
    </div>
  );
}

/** "How this settles": the rule, the data source, who can settle, the windows, INVALID, and the keys. */
export function HowItSettles({ m }: { m: MarketView }) {
  const challengeSecs = slotsToSeconds(m.challenge_slots);
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="settles">
      <div className="flex items-center gap-2">
        <ShieldCheck size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
        <h2 id="settles" className="text-[24px]">
          How this market settles
        </h2>
      </div>
      <dl className="mt-4">
        <Row k="Decided by">{sourceLine(m)}</Row>
        {m.rule_kind === "pyth_price" && (
          <Row k="The reading that counts">
            The first {feedName(m.rule)} reading published at or after {utcDate(m.close_ts)}. A reading posted later can be replaced by an earlier one for{" "}
            {duration(challengeSecs)}; earliest wins. Readings with a confidence band wider than {(Number(m.rule.max_conf_bps) / 100).toFixed(2)}% are refused.
          </Row>
        )}
        {(m.rule_kind === "token_balance" || m.rule_kind === "token_supply") && (
          <Row k="The reading that counts">
            The first on-chain read at or after {utcDate(m.close_ts)}: {m.rule_kind === "token_balance" ? "the account's balance" : "the token's supply"} must be{" "}
            {m.rule.cmp === "gte" ? "at least" : m.rule.cmp === "gt" ? "more than" : m.rule.cmp === "lte" ? "at most" : "less than"} {tokenAmount(m.rule, Number(m.rule.threshold))}.
            The program reads the account itself, so the reading cannot be faked.
          </Row>
        )}
        {m.rule_kind === "question" && (
          <Row k="How the answer is found">
            After close, anyone proposes YES, NO or INVALID with a bond of {usd(Number(m.rule.proposal_bond))} USDC. Anyone who disagrees disputes by posting double the bond.
            After two disputes the question goes to a staked vote with sealed ballots. The losing side's bonds and stakes pay the winners; if the vote ties, or nobody
            bonded the result, every stake and bond goes back to whoever posted it.
          </Row>
        )}
        <Row k="Who can settle">
          Anyone, by sending one transaction.{" "}
          {m.rule_kind === "question"
            ? `Whoever settles it earns a ${usd(m.keeper_bounty)} USDC bounty from the creator.`
            : `The person who posts the deciding reading earns a ${usd(m.keeper_bounty)} USDC bounty from the creator.`}
        </Row>
        <Row k="If it can't be decided">
          {m.rule_kind === "pyth_price"
            ? `If no acceptable reading is posted within ${m.rule.max_delay_secs} seconds of close (plus a 10-minute grace period to post one), the market settles INVALID.`
            : m.rule_kind === "question"
              ? "Voters can choose INVALID, and a tied or empty vote is INVALID, with every stake and bond returned."
              : "Token readings never fail, so this market always settles YES or NO."}{" "}
          INVALID pays every YES and NO token half a USDC.
        </Row>
        <Row k="Keys">
          No one holds a key that decides or changes the outcome. The rule above was fixed when the market was created and is hashed into its event id; the program has no
          admin, pause or upgrade switch for markets.
        </Row>
        <Row k="Check it yourself">
          <span className="flex flex-wrap gap-x-5 gap-y-1">
            <ExplorerLink id={m.address}>Market account</ExplorerLink>
            {m.rule.feed_account && <ExplorerLink id={String(m.rule.feed_account)}>Pyth price feed</ExplorerLink>}
            {m.rule.account && <ExplorerLink id={String(m.rule.account)}>Token account</ExplorerLink>}
            {m.rule.mint && <ExplorerLink id={String(m.rule.mint)}>Token mint</ExplorerLink>}
          </span>
        </Row>
      </dl>
      <details className="mt-2 border-t border-line pt-3">
        <summary className="cursor-pointer text-[14px] text-muted">The rule, exactly as stored</summary>
        <p className="mt-3 text-[15px] leading-relaxed text-soft">{m.rule_text}</p>
        <dl className="mt-3 grid gap-1 text-[13px] text-muted">
          <div>
            Event id <span className="num break-all text-soft">{m.event_id}</span>
          </div>
          <div>
            Creator <span className="num break-all text-soft">{m.creator}</span>
          </div>
        </dl>
      </details>
    </section>
  );
}

/** After close: post the reading, settle, or the outcome banner and redeem. */
export function SettlePanel({ m, position, onDone }: { m: MarketView; position: PortfolioView["positions"][number] | null; onDone: () => void }) {
  const slot = useSlot(400);
  const { run, progress, busy, actor } = useTx();
  const now = Date.now() / 1000;
  if (m.close_ts > now && m.status === "trading") return null;

  if (m.status === "settled") {
    const pays = position ? position.redeemable : 0;
    return (
      <div className="card overflow-hidden" style={{ borderColor: OUT_COLOR[m.outcome] }}>
        <div className="p-5" style={{ background: `color-mix(in oklab, ${OUT_COLOR[m.outcome]} 12%, var(--p-surface))` }}>
          <p className="label">Final outcome</p>
          <p className="mt-1 text-[40px] leading-none" style={{ color: OUT_COLOR[m.outcome] }}>
            {m.outcome.toUpperCase()}
          </p>
          <p className="mt-3 text-soft">
            {m.outcome === "invalid"
              ? "The market could not be decided by its rule. Every YES and every NO token redeems for 0.50 USDC."
              : `Each ${m.outcome.toUpperCase()} token redeems for 1 USDC. ${m.outcome === "yes" ? "NO" : "YES"} tokens are worth nothing.`}
            {m.observation && m.rule_kind === "pyth_price" && ` Deciding reading: ${m.observation.value_display ?? m.observation.value}, published ${utcDate(m.observation.publish_time)}.`}
          </p>
        </div>
        <div className="p-5">
          {position && (position.yes > 0 || position.no > 0) ? (
            <>
              <p className="text-soft">
                You hold {fmtShares(position.yes)} YES and {fmtShares(position.no)} NO, worth <span className="num text-ink">{usd(pays)} USDC</span>.
              </p>
              <button
                type="button"
                className="btn btn--primary btn--block mt-4"
                disabled={busy || pays === 0}
                onClick={async () => {
                  if (!actor.address) return actor.connect();
                  const r = await run({ type: "redeem", owner: actor.address, market: m, yes: BigInt(position.yes), no: BigInt(position.no) }, { success: `Redeemed ${usd(pays)} USDC` });
                  if (r) onDone();
                }}
              >
                {pays === 0 ? "Nothing to redeem" : `Redeem ${usd(pays)} USDC`}
              </button>
            </>
          ) : (
            <p className="text-soft">{actor.address ? "You hold no tokens in this market." : "Connect a wallet to see and redeem your tokens."}</p>
          )}
          {progress && (
            <div className="mt-4">
              <FinalityTimer progress={progress} />
            </div>
          )}
          {m.rule_kind === "question" && actor.address && <StakePayouts m={m} owner={actor.address} />}
        </div>
      </div>
    );
  }

  if (m.rule_kind === "question") return <QuestionPanel m={m} onDone={onDone} />;

  // Price and token markets after close.
  const obs = m.observation;
  const windowOpen = obs ? slot < obs.challenge_end_slot : false;
  // The program allows INVALID only after the reading window plus a 600 s grace period to post one.
  const invalidAt = m.rule_kind === "pyth_price" ? m.close_ts + Number(m.rule.max_delay_secs) + 600 : Infinity;
  const canInvalid = !obs && now > invalidAt;
  const value = obs
    ? m.rule_kind === "pyth_price"
      ? obs.value_display ?? fmtScaled(obs.value, Number(m.rule.expo))
      : tokenAmount(m.rule, obs.value)
    : null;

  return (
    <div className="card p-5">
      <p className="label">After close</p>
      {obs ? (
        <>
          <p className="mt-1 text-[20px]">Reading posted: {value}</p>
          <p className="mt-2 text-soft">
            Published {utcDate(obs.publish_time)}.{" "}
            {windowOpen ? (
              <>
                An earlier reading can still replace it for <SlotCountdown until={obs.challenge_end_slot} />.
              </>
            ) : (
              "The challenge window is over. Anyone can settle now."
            )}
          </p>
        </>
      ) : (
        <>
          <p className="mt-1 text-[20px]">Waiting for the deciding reading</p>
          <p className="mt-2 text-soft">
            {canInvalid
              ? "No acceptable reading arrived in time. Anyone can settle the market as INVALID."
              : "Keepers usually post it within seconds of close. Anyone can post it: the program checks it, not the sender."}
          </p>
        </>
      )}
      <div className="mt-4 grid gap-2">
        {!obs && !canInvalid && (
          <button
            type="button"
            className="btn btn--primary btn--block"
            disabled={busy}
            onClick={async () => {
              if (!actor.address) return actor.connect();
              if (await run({ type: "observe", observer: actor.address, market: m }, { success: "Reading posted" })) onDone();
            }}
          >
            Post the reading
          </button>
        )}
        {(canInvalid || (obs && !windowOpen)) && (
          <button
            type="button"
            className="btn btn--primary btn--block"
            disabled={busy}
            onClick={async () => {
              if (!actor.address) return actor.connect();
              if (await run({ type: "settle", settler: actor.address, market: m }, { success: "Market settled" })) onDone();
            }}
          >
            Settle the market
          </button>
        )}
      </div>
      {progress && (
        <div className="mt-4">
          <FinalityTimer progress={progress} />
        </div>
      )}
    </div>
  );
}

/** Bonds and the vote this wallet can collect on a settled question market. Keepers push these too. */
function StakePayouts({ m, owner }: { m: MarketView; owner: string }) {
  const stakes = useLoad((s) => s.stakes(m, owner), [m.address, owner], { market: m.address });
  const { run, busy, actor, progress } = useTx();
  const s = stakes.data;
  if (!s || (!s.bonds.length && !s.vote)) return null;
  const pay = stakePayouts(m, s);
  const tied = isTied(m);
  const rows: Array<{ key: string; label: string; amount: number | null; claimed: boolean; action: () => Promise<unknown> }> = [
    ...s.bonds.map((b) => ({
      key: `bond-${b.round}`,
      label: `${b.round === 0 ? "Proposal" : `Dispute ${b.round}`} bond on ${b.outcome.toUpperCase()}, ${usd(b.amount)} USDC`,
      amount: pay.bonds.get(b.round) ?? null,
      claimed: b.claimed,
      action: () => run({ type: "claimBond", payer: actor.address!, market: m, round: b.round, owner }, { success: "Bond payout collected" }),
    })),
    ...(s.vote
      ? [
          {
            key: "vote",
            label: `Vote ${s.vote.revealed ? `for ${s.vote.choice.toUpperCase()}` : "never revealed"}, ${usd(s.vote.stake)} USDC staked`,
            amount: pay.vote,
            claimed: s.vote.claimed,
            action: () => run({ type: "claimVote", payer: actor.address!, market: m, owner }, { success: "Vote payout collected" }),
          },
        ]
      : []),
  ];
  return (
    <div className="mt-5 border-t border-line pt-4">
      <p className="text-[16px]">Your bonds and vote</p>
      <p className="mt-1 text-[14px] text-soft">
        {tied ? "The vote tied, so every bond and stake is returned in full." : "Bonds and stakes on the result share the losing side's. Keepers push these payouts; you can collect yours now."}
      </p>
      <ul className="mt-3 grid gap-2">
        {rows.map((r) => (
          <li key={r.key} className="flex items-center justify-between gap-3 border-t border-line pt-2">
            <span className="text-[15px]">
              {r.label}
              <span className="block text-[13px] text-muted">{r.claimed ? "Paid out" : r.amount === 0 ? "Pays nothing: it was on the losing side" : r.amount !== null ? `Pays ${usd(r.amount)} USDC` : "Pays its share"}</span>
            </span>
            {!r.claimed && r.amount !== 0 && (
              <button
                type="button"
                className="btn btn--secondary btn--sm"
                disabled={busy}
                onClick={async () => {
                  if (await r.action()) stakes.reload();
                }}
              >
                Collect
              </button>
            )}
          </li>
        ))}
      </ul>
      {progress && (
        <div className="mt-3">
          <FinalityTimer progress={progress} />
        </div>
      )}
    </div>
  );
}

const CHOICES: Choice[] = ["yes", "no", "invalid"];

function ChoicePicker({ value, onChange, exclude }: { value: Choice | null; onChange: (c: Choice) => void; exclude?: string }) {
  return (
    <div className="grid grid-cols-3 gap-2" role="group" aria-label="Outcome">
      {CHOICES.filter((c) => c !== exclude).map((c) => (
        <button
          key={c}
          type="button"
          className="choice"
          aria-pressed={value === c}
          data-on={value === c ? (c === "no" ? "no" : "yes") : undefined}
          style={value === c && c === "invalid" ? { borderColor: "var(--p-accent)", background: "color-mix(in oklab, var(--p-accent) 16%, var(--p-bg))" } : undefined}
          onClick={() => onChange(c)}
        >
          {c.toUpperCase()}
        </button>
      ))}
    </div>
  );
}

/** Propose, dispute (double the bond), commit a sealed vote, reveal it, settle. */
export function QuestionPanel({ m, onDone }: { m: MarketView; onDone: () => void }) {
  const slot = useSlot(400);
  const { run, progress, busy, actor } = useTx();
  const { toast } = useDialog();
  const [choice, setChoice] = useState<Choice | null>(null);
  const [stakeText, setStakeText] = useState("50");
  const [sealed, setSealed] = useState<SealedVote | null>(() => (actor.address ? loadVote(m.address, actor.address) : null));
  const fileRef = useRef<HTMLInputElement>(null);
  const q = m.question!;
  const base = Number(m.rule.proposal_bond);

  const wrap = (title: string, body: ReactNode, children: ReactNode, icon = <Gavel size={20} aria-hidden />) => (
    <div className="card p-5">
      <p className="flex items-center gap-2 text-[20px]">
        {icon} {title}
      </p>
      <div className="mt-2 text-soft">{body}</div>
      <div className="mt-4 grid gap-3">{children}</div>
      {progress && <FinalityTimer progress={progress} />}
    </div>
  );

  const need = () => {
    if (!actor.address) {
      actor.connect();
      return false;
    }
    return true;
  };

  if (m.status === "trading") {
    return wrap(
      "Propose the answer",
      <>
        The question closed {relative(m.close_ts)}. Post a bond of <span className="num text-ink">{usd(base)} USDC</span> on the answer you believe. If nobody disputes it within{" "}
        {duration(slotsToSeconds(m.challenge_slots))}, it stands and your bond comes back.
      </>,
      <>
        <ChoicePicker value={choice} onChange={setChoice} />
        <button
          type="button"
          className="btn btn--primary btn--block"
          disabled={busy || !choice}
          onClick={async () => {
            if (!need() || !choice) return;
            if (await run({ type: "bond", poster: actor.address!, market: m, round: 0, choice, amount: BigInt(base) }, { success: "Answer proposed" })) onDone();
          }}
        >
          {choice ? `Propose ${choice.toUpperCase()} with ${usd(base)} USDC` : "Choose an answer"}
        </button>
      </>,
    );
  }

  if (m.status === "proposed") {
    const open = slot < q.challenge_end_slot;
    const doubled = q.current_bond * 2;
    if (!open) {
      return wrap(
        `${q.proposed_outcome.toUpperCase()} stands`,
        "Nobody disputed the proposal in time. Anyone can settle the market now.",
        <button
          type="button"
          className="btn btn--primary btn--block"
          disabled={busy}
          onClick={async () => {
            if (need() && (await run({ type: "settle", settler: actor.address!, market: m }, { success: "Market settled" }))) onDone();
          }}
        >
          Settle the market
        </button>,
      );
    }
    return wrap(
      `Proposed: ${q.proposed_outcome.toUpperCase()}`,
      <>
        Backed by a <span className="num text-ink">{usd(q.current_bond)} USDC</span> bond. It stands unless someone disputes within <SlotCountdown until={q.challenge_end_slot} />. To dispute, post{" "}
        <span className="num text-ink">{usd(doubled)} USDC</span>, double the current bond, on another answer.
        {q.dispute_round + 1 >= 2 && " This would be the second dispute, which sends the question to a staked vote."}
      </>,
      <>
        <ChoicePicker value={choice} onChange={setChoice} exclude={q.proposed_outcome} />
        <button
          type="button"
          className="btn btn--primary btn--block"
          disabled={busy || !choice}
          onClick={async () => {
            if (!need() || !choice) return;
            if (await run({ type: "bond", poster: actor.address!, market: m, round: q.dispute_round + 1, choice, amount: BigInt(doubled) }, { success: "Dispute posted" })) onDone();
          }}
        >
          {choice ? `Dispute with ${choice.toUpperCase()}: ${usd(doubled)} USDC` : "Choose another answer"}
        </button>
      </>,
      <Scales size={20} aria-hidden />,
    );
  }

  // Voting
  const committing = slot < q.vote_commit_end_slot;
  const revealing = !committing && slot < q.vote_reveal_end_slot;
  if (committing) {
    const stake = parseAmount(stakeText, m.collateral_decimals);
    return wrap(
      "Vote on the answer",
      <>
        Two disputes sent this question to a vote. Stake USDC on the answer you believe; ballots stay sealed until reveal, then the side with the most stake wins and is paid
        by the others. Sealed votes close in <SlotCountdown until={q.vote_commit_end_slot} />. <span className="num text-ink">{usd(q.total_stake)} USDC</span> is staked so far.
      </>,
      sealed ? (
        <div className="grid gap-3">
          <p className="text-[15px]">
            Your sealed vote: <span className="text-ink">{sealed.choice.toUpperCase()}</span>, {usd(sealed.stake)} USDC. Keep the file: you need it to reveal from another device.
          </p>
          <button type="button" className="btn btn--secondary" onClick={() => downloadVote(sealed)}>
            <DownloadSimple size={16} aria-hidden /> Download vote file
          </button>
        </div>
      ) : (
        <>
          <ChoicePicker value={choice} onChange={setChoice} />
          <div className="field">
            <label htmlFor="stake">Stake (USDC)</label>
            <input id="stake" className="input input--num" inputMode="decimal" value={stakeText} onChange={(e) => setStakeText(e.target.value)} />
          </div>
          <button
            type="button"
            className="btn btn--primary btn--block"
            disabled={busy || !choice || !stake}
            onClick={async () => {
              if (!need() || !choice || !stake) return;
              const v = sealVote(m.address, actor.address!, choice, Number(stake));
              saveVote(v);
              const r = await run({ type: "commit", voter: actor.address!, market: m, commitment: hexToBytes(v.commitment), stake, choice }, { success: "Sealed vote committed" });
              if (r) {
                setSealed(v);
                downloadVote(v);
                onDone();
              }
            }}
          >
            {choice ? `Seal ${choice.toUpperCase()} with ${stake ? usd(stake) : "0.00"} USDC` : "Choose an answer"}
          </button>
          <p className="text-[13px] text-muted">A random secret is made in your browser and saved here; the vote file downloads when you commit.</p>
        </>
      ),
      <Scales size={20} aria-hidden />,
    );
  }
  if (revealing) {
    return wrap(
      "Reveal your vote",
      <>Sealed voting is over. Reveal within <SlotCountdown until={q.vote_reveal_end_slot} /> or your stake goes to the voters who did.</>,
      <>
        {sealed ? (
          <button
            type="button"
            className="btn btn--primary btn--block"
            disabled={busy}
            onClick={async () => {
              if (!need()) return;
              if (await run({ type: "reveal", voter: actor.address!, market: m, choice: sealed.choice, salt: hexToBytes(sealed.salt) }, { success: "Vote revealed" })) onDone();
            }}
          >
            Reveal {sealed.choice.toUpperCase()}
          </button>
        ) : (
          <p className="text-[15px]">No sealed vote from this wallet is saved in this browser.</p>
        )}
        <button type="button" className="btn btn--secondary" onClick={() => fileRef.current?.click()}>
          <UploadSimple size={16} aria-hidden /> Load a vote file
        </button>
        <input
          ref={fileRef}
          type="file"
          accept="application/json"
          className="hidden"
          aria-label="Vote file"
          onChange={async (e) => {
            const f = e.target.files?.[0];
            if (!f) return;
            try {
              const v = parseVoteFile(await f.text());
              if (v.market !== m.address) throw new Error("This file is for another market.");
              saveVote(v);
              setSealed(v);
            } catch (err) {
              toast({ title: "That file can't be used", body: err instanceof Error ? err.message : String(err), tone: "error" });
            }
          }}
        />
      </>,
    );
  }
  const v = q.votes;
  return wrap(
    "Votes are in",
    <>
      Revealed stake: YES {usd(v.yes)}, NO {usd(v.no)}, INVALID {usd(v.invalid)} USDC. The most stake wins; a tie is INVALID. Anyone can settle now.
    </>,
    <button
      type="button"
      className="btn btn--primary btn--block"
      disabled={busy}
      onClick={async () => {
        if (need() && (await run({ type: "settle", settler: actor.address!, market: m }, { success: "Market settled" }))) onDone();
      }}
    >
      Settle the market
    </button>,
  );
}

/** This wallet's cleared-but-undelivered orders, with a Claim now button each. */
export function ClaimList({ m, unclaimed, onDone }: { m: MarketView; unclaimed: PortfolioView["unclaimed"]; onDone: () => void }) {
  const { run, busy, actor } = useTx();
  const mine = unclaimed.filter((u) => u.market === m.address);
  if (!mine.length) return null;
  return (
    <div className="card p-5">
      <p className="text-[18px]">Ready to deliver</p>
      <p className="mt-1 text-[14px] text-soft">Keepers push these to your wallet. If one hasn't arrived, claim it yourself.</p>
      <ul className="mt-3 grid gap-2">
        {mine.map((u) => (
          <li key={`${u.batch_id}-${u.order.index}`} className="flex items-center justify-between gap-3 border-t border-line pt-2">
            <span className="text-[15px]">
              {u.order.state === "excluded" ? "Refund" : `${fmtShares(u.order.shares)} ${u.order.side.toUpperCase()}`}
              <span className="text-muted">
                {" "}
                · batch #{u.batch_id}
                {u.price !== null && u.order.state === "filled" ? ` at ${cents(u.price)}` : ""}
              </span>
            </span>
            <button
              type="button"
              className="btn btn--secondary btn--sm"
              disabled={busy}
              onClick={async () => {
                if (!actor.address) return actor.connect();
                const r = await run(
                  { type: "claim", payer: actor.address, market: m, batchId: u.batch_id, index: u.order.index, owner: u.order.owner, side: u.order.side },
                  { success: "Delivered to your wallet" },
                );
                if (r) onDone();
              }}
            >
              Claim now
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Complete sets: 1 USDC ↔ 1 YES + 1 NO, never moves the price. */
export function CompleteSets({ m, position, onDone }: { m: MarketView; position: { yes: number; no: number } | null; onDone: () => void }) {
  const { run, progress, busy, actor } = useTx();
  const [text, setText] = useState("10");
  const amt = parseAmount(text, m.collateral_decimals);
  const pairs = position ? Math.min(position.yes, position.no) : 0;
  if (m.status === "settled") return null;
  const canMint = m.close_ts > Date.now() / 1000;
  return (
    <details className="card p-5">
      <summary className="cursor-pointer text-[16px]">
        Advanced: YES + NO pairs
        <Hint>One USDC always makes one YES and one NO token, and a pair always turns back into one USDC. Useful for market makers; it never moves the price.</Hint>
      </summary>
      <div className="mt-4 grid gap-3">
        <div className="field">
          <label htmlFor="sets">Pairs</label>
          <input id="sets" className="input input--num" inputMode="decimal" value={text} onChange={(e) => setText(e.target.value)} />
          <span className="field__hint">You hold {fmtShares(pairs)} complete pairs.</span>
        </div>
        <div className="grid grid-cols-2 gap-2">
          <button
            type="button"
            className="btn btn--secondary"
            disabled={busy || !amt || !canMint}
            onClick={async () => {
              if (!actor.address) return actor.connect();
              if (amt && (await run({ type: "sets", owner: actor.address, market: m, amount: amt, mint: true }, { success: "Pairs made" }))) onDone();
            }}
          >
            Make pairs
          </button>
          <button
            type="button"
            className="btn btn--secondary"
            disabled={busy || !amt || Number(amt ?? 0n) > pairs}
            onClick={async () => {
              if (!actor.address) return actor.connect();
              if (amt && (await run({ type: "sets", owner: actor.address, market: m, amount: amt, mint: false }, { success: "Pairs turned into USDC" }))) onDone();
            }}
          >
            Return pairs
          </button>
        </div>
        {progress && <FinalityTimer progress={progress} />}
      </div>
    </details>
  );
}
