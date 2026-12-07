import { ShieldCheck } from "@phosphor-icons/react";
import { ReactNode, useState } from "react";
import { Link } from "react-router";
import { useLoad, useSlot } from "../lib/data";
import { cents, duration, fmtScaled, parseAmount, shares as fmtShares, slotsToSeconds, usd } from "../lib/format";
import { useTimes, When } from "../lib/timezone";
import { durationWords, INVALID_GRACE_SECS, priceTestWords, testOf } from "../lib/price";
import { CMP_WORDS, feedName, feedPrice, sourceLine, tokenAmount, webRule } from "../lib/render";
import type { MarketView, PortfolioView } from "../lib/types";
import { invalidPaysWords, settledInvalidWords } from "../lib/invalid";
import { neverOpened } from "../lib/marketlist";
import { agreementLine, challengeWhen, evidenceBySource, evidenceComplete, fmtDuration, ruleSources, sourcesNeeded } from "../lib/webproof";
import { ExplorerLink, Hint, SlotCountdown } from "./bits";
import { FinalityTimer, useTx } from "./tx";
import { CliCommand, TsCountdown, WitnessLink } from "./WebProof";
import { MarketBackingLine, PriceWitnessNote } from "./WitnessPayoff";
import { CASH } from "../lib/cash";

const OUT_COLOR: Record<string, string> = { yes: "var(--yes)", no: "var(--no)", invalid: "var(--p-accent)", none: "var(--p-muted)" };

function Row({ k, children }: { k: string; children: ReactNode }) {
  return (
    <div className="grid gap-1 border-t border-line py-3 sm:grid-cols-[180px_1fr] sm:gap-6">
      <dt className="text-[14px] text-muted">{k}</dt>
      <dd className="m-0 min-w-0 text-[16px] leading-relaxed [overflow-wrap:anywhere]">{children}</dd>
    </div>
  );
}

function WebRows({ m }: { m: MarketView }) {
  const times = useTimes();
  const r = webRule(m.rule);
  const sources = ruleSources(r);
  const witnesses = useLoad((s) => s.witnesses(), [], { refreshMs: 120_000 });
  return (
    <>
      <Row k={sources.length > 1 ? "The readings that count" : "The reading that counts"}>
        {sources.length === 1 ? (
          <>
            A plain GET of{" "}
            <a className="link break-all" href={sources[0].url} target="_blank" rel="noreferrer">
              {sources[0].url}
            </a>{" "}
            where {sources[0].check_text}.{" "}
          </>
        ) : (
          <>
            A plain GET of each listed source, where its own check holds:
            <ol className="my-2 grid list-none gap-1.5 p-0">
              {sources.map((s, i) => (
                <li key={i} className="text-[15px]">
                  <span className="num text-muted">({i + 1})</span>{" "}
                  <a className="link break-all" href={s.url} target="_blank" rel="noreferrer">
                    {s.url}
                  </a>
                  , where {s.check_text}.
                </li>
              ))}
            </ol>
            {agreementLine(r)}{" "}
          </>
        )}
        {r.mode === "final_result"
          ? `This is a final record: evidence either way counts from ${r.observe_after > 0 ? times.dateTime(r.observe_after) : "creation"} until ${fmtDuration(r.grace_secs)} after close, and the first evidence posted stops trading.`
          : `YES needs a reading fetched before close${r.observe_after > 0 ? ` (and after ${times.dateTime(r.observe_after)})` : ""}; NO needs readings fetched after close, posted between ${r.max_age_secs} seconds and ${fmtDuration(r.grace_secs)} after it.`}{" "}
        Each reading must be posted within {r.max_age_secs} seconds of its fetch.
      </Row>
      <Row k="Witnesses">
        <span className="block">
          {r.threshold} of these {r.witnesses.length} registered witnesses must sign the same result (n − f, tolerating f = {r.fault_tolerance ?? r.witnesses.length - r.threshold}{" "}
          faulty). Each stakes SOL that anyone can have slashed by showing two contradictory statements it signed about one fetch.
        </span>
        <span className="mt-2 flex flex-wrap gap-x-4 gap-y-1">
          {r.witnesses.map((w) => (
            <WitnessLink key={w} address={w} witnesses={witnesses.data} />
          ))}
        </span>
        <span className="mt-3 block">
          <MarketBackingLine m={m} />
        </span>
      </Row>
      <Row k="If it's challenged">
        {r.mode === "before_deadline" && "A YES claim can't be challenged: its readings already show the check held before close, and nothing seen later undoes that. Against a NO claim, d"}
        {r.mode === "before_deadline" ? "uring" : "During"} the challenge window ({duration(slotsToSeconds(m.challenge_slots))}
        {sources.length > 1 ? ", which starts once enough sources have shown the claim" : ""}), f + 1 = {r.challenge_threshold} listed witness
        {r.challenge_threshold === 1 ? "" : "es"} who signed{" "}
        {r.mode === "before_deadline" ? "a reading showing the check hold" : "the opposite reading"}
        {sources.length > 1 ? " on any listed source" : ""}{" "}
        {r.mode === "before_deadline" ? "before close" : "from a minute before the claim's readings until a minute after it was posted"} make the market
        settle INVALID: at least one honest witness disagrees, so the source or the claim is in doubt. Nothing is forfeited.
        {sources.length > 1 && " A challenge before enough sources have shown the claim settles it INVALID at once."}
      </Row>
    </>
  );
}

/** "How this settles": the rule, the data source, who can settle, the windows, INVALID, and the keys. */
export function HowItSettles({ m }: { m: MarketView }) {
  const challengeSecs = slotsToSeconds(m.challenge_slots);
  const cmp = (m.rule.cmp ?? "gte") as keyof typeof CMP_WORDS;
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="settles">
      <div className="flex items-center gap-2">
        <ShieldCheck size={22} style={{ color: "var(--p-accent)" }} aria-hidden />
        <h2 id="settles" className="text-[24px]">
          How this market settles
        </h2>
      </div>
      <dl className="mt-4">
        <Row k="Follows from">{sourceLine(m)}</Row>
        {m.rule_kind === "pyth_price" && (
          <Row k="The readings that count">
            The median of three {feedName(m.rule)} readings: the feed's first update at or after <When ts={m.close_ts} />, 30 seconds after and 60 seconds after. YES if
            the median is {priceTestWords(testOf(m.rule), Number(m.rule.expo ?? 0))}
            {testOf(m.rule).type === "move" && m.open_price_display ? (
              <>
                {" "}
                (the opening price was <span title={m.open_price_display}>{feedPrice(m.rule, m.open_price_display)}</span>)
              </>
            ) : (
              ""
            )}
            . A reading that isn't provably the first
            after its time can be replaced by an earlier one for {duration(challengeSecs)}. Readings with a confidence band wider than{" "}
            {(Number(m.rule.max_conf_bps) / 100).toFixed(2)}% are refused.
          </Row>
        )}
        {m.rule_kind === "pyth_price" && ((m.rule.witnesses as string[] | undefined) ?? []).length > 0 && (
          <Row k="Witnesses">
            <PriceWitnessNote m={m} />
          </Row>
        )}
        {(m.rule_kind === "token_balance" || m.rule_kind === "token_supply") && (
          <Row k="The reading that counts">
            The first on-chain read at or after <When ts={m.close_ts} />: {m.rule_kind === "token_balance" ? "the account's balance" : "the token's supply"} must be {CMP_WORDS[cmp]}{" "}
            {tokenAmount(m.rule, Number(m.rule.threshold))}. The program reads the account itself, so the reading cannot be faked.
          </Row>
        )}
        {m.rule_kind === "web_proof" && <WebRows m={m} />}
        {m.rule_kind === "question" && (
          <Row k="Retired">
            Markets decided by bonded answers and votes are retired. This one was created before that; nobody can propose or vote on it, and after close anyone can settle it
            INVALID.
          </Row>
        )}
        <Row k="Who can settle">
          Anyone, by sending one transaction.{" "}
          {m.rule_kind === "question"
            ? "There is no reading to post."
            : m.rule_kind === "web_proof"
              ? `The creator's ${usd(m.keeper_bounty)} ${CASH} bounty goes to whoever posted the claim, or to the challenger if a challenge made it INVALID${
                  ruleSources(webRule(m.rule)).length > 1 ? ", or to whoever settles if too few sources showed the claim in time" : ""
                }.`
              : `The person who posts the deciding reading earns a ${usd(m.keeper_bounty)} ${CASH} bounty from the creator.`}
        </Row>
        <Row k="If there's no valid result">
          {m.rule_kind === "pyth_price"
            ? `If no acceptable reading is posted within ${m.rule.max_delay_secs} seconds of close (plus a grace period of ${durationWords(INVALID_GRACE_SECS)} to post one), the market settles INVALID.`
            : m.rule_kind === "web_proof"
              ? `If no readable evidence arrives by ${fmtDuration(webRule(m.rule).grace_secs)} after close (the site was down, or the page changed shape)${
                  ruleSources(webRule(m.rule)).length > 1 ? `, or fewer than ${sourcesNeeded(webRule(m.rule))} sources show the claim by then` : ""
                }, the market settles INVALID. A page that can't be read never counts as YES or NO.`
              : m.rule_kind === "question"
                ? "Always: a retired question market settles INVALID."
                : "Token readings never fail, so this market always settles YES or NO."}{" "}
          {m.invalid?.text ?? "If it settles INVALID, every YES and NO token redeems for half."}
        </Row>
        <Row k="Keys">
          No one holds a key that changes the outcome or overrides the rule. The rule was fixed when the market was created and is hashed into its event id; the program has no
          admin, pause or upgrade switch for markets.
        </Row>
        <Row k="Check it yourself">
          <span className="flex flex-wrap gap-x-5 gap-y-1">
            <ExplorerLink id={m.address}>Market account</ExplorerLink>
            {m.rule.feed_account && <ExplorerLink id={String(m.rule.feed_account)}>Pyth price feed</ExplorerLink>}
            {m.rule.account && <ExplorerLink id={String(m.rule.account)}>Token account</ExplorerLink>}
            {m.rule.mint && <ExplorerLink id={String(m.rule.mint)}>Token mint</ExplorerLink>}
            {m.rule_kind === "web_proof" && (
              <Link to="/sources" className="link">
                Observation history of {webRule(m.rule).host}
              </Link>
            )}
          </span>
          <span className="mt-2 block text-[13px] text-muted">
            Event id <span className="num break-all text-soft">{m.event_id}</span>
            <br />
            Creator <span className="num break-all text-soft">{m.creator}</span>
          </span>
        </Row>
      </dl>
    </section>
  );
}

function SettleButton({ m, onDone, label = "Settle the market" }: { m: MarketView; onDone: () => void; label?: string }) {
  const { run, progress, busy, actor } = useTx();
  return (
    <>
      <button
        type="button"
        className="btn btn--primary btn--block"
        disabled={busy}
        onClick={async () => {
          if (!actor.address) return actor.connect();
          if (await run({ type: "settle", settler: actor.address, market: m }, { success: "Market settled" })) onDone();
        }}
      >
        {label}
      </button>
      {progress && <FinalityTimer progress={progress} />}
    </>
  );
}

/** Web-proof markets once trading has stopped: where the evidence stands and, when it's time, Settle. */
function WebSettle({ m, onDone }: { m: MarketView; onDone: () => void }) {
  const slot = useSlot(400);
  const now = Date.now() / 1000;
  const r = webRule(m.rule);
  const e = m.evidence;
  const grace = m.close_ts + r.grace_secs;
  if (!e) {
    const canInvalid = now > grace;
    return (
      <div className="card p-5">
        <p className="label">After close</p>
        <p className="mt-1 text-[20px]">{canInvalid ? "No evidence arrived" : "Waiting for witness evidence"}</p>
        <p className="mt-2 text-soft">
          {canInvalid ? (
            `Nobody posted readable evidence in time. Anyone can settle the market INVALID: ${invalidPaysWords(m)}.`
          ) : (
            <>
              Keepers ask the listed witnesses and post their signed readings. Evidence can be posted for <TsCountdown until={grace} />; after that the market settles INVALID.
            </>
          )}
        </p>
        <div className="mt-4 grid gap-2">{canInvalid ? <SettleButton m={m} onDone={onDone} label="Settle as INVALID" /> : <CliCommand cmd={`predicant prove ${m.address}`} />}</div>
      </div>
    );
  }
  if (!e.challenged && !evidenceComplete(e)) {
    // Some sources have shown the claim, not enough yet: the challenge window hasn't started.
    const shown = evidenceBySource(e).length;
    const need = sourcesNeeded(r);
    const late = now > grace;
    return (
      <div className="card p-5">
        <p className="label">Evidence posted</p>
        <p className="mt-1 text-[20px]" style={{ color: late ? "var(--p-accent)" : undefined }}>
          {late ? "Too few sources: settles INVALID" : `${e.claim_outcome.toUpperCase()} shown on ${shown} of ${need} sources`}
        </p>
        <p className="mt-2 text-soft">
          {late ? (
            `Not enough sources showed the claim before the evidence deadline. Anyone can settle the market INVALID: ${invalidPaysWords(m)}.`
          ) : (
            <>
              Trading has stopped. {need - shown} more source{need - shown === 1 ? "" : "s"} must show it within <TsCountdown until={grace} />; the challenge window starts then. If
              they don't, the market settles INVALID.
            </>
          )}
        </p>
        <div className="mt-4 grid gap-2">{late ? <SettleButton m={m} onDone={onDone} label="Settle as INVALID" /> : <CliCommand cmd={`predicant prove ${m.address}`} />}</div>
      </div>
    );
  }
  const windowOpen = !!m.observation && slot > 0 && slot < m.observation.challenge_end_slot;
  const settles = e.challenged ? "invalid" : e.claim_outcome;
  const color = settles === "yes" ? "var(--yes)" : settles === "no" ? "var(--no)" : "var(--p-accent)";
  return (
    <div className="card p-5">
      <p className="label">Evidence posted</p>
      <p className="mt-1 text-[20px]" style={{ color }}>
        {e.challenged ? "Challenged: settles INVALID" : `${e.claim_outcome.toUpperCase()} claimed`}
      </p>
      <p className="mt-2 text-soft">
        {windowOpen ? (
          e.challenged ? (
            <>
              {e.challenge_sightings.length} listed witnesses saw the opposite {challengeWhen(webRule(m.rule).mode)}. Anyone can settle once the window ends in{" "}
              <SlotCountdown until={m.observation!.challenge_end_slot} />.
            </>
          ) : (
            <>
              Trading has stopped. f + 1 = {r.challenge_threshold} listed witnesses who saw the opposite can still challenge it for{" "}
              <SlotCountdown until={m.observation!.challenge_end_slot} />; a challenge makes it INVALID.
            </>
          )
        ) : e.challenged ? (
          `The challenge stands: anyone can settle now as INVALID: ${invalidPaysWords(m)}.`
        ) : (
          `No challenge arrived. Anyone can settle now: ${e.claim_outcome.toUpperCase()}.`
        )}
      </p>
      <div className="mt-4 grid gap-2">{!windowOpen ? <SettleButton m={m} onDone={onDone} /> : !e.challenged ? <CliCommand cmd={`predicant challenge ${m.address}`} /> : null}</div>
    </div>
  );
}

/** After close: post the reading, settle, or the outcome banner and redeem. */
export function SettlePanel({ m, position, onDone }: { m: MarketView; position: PortfolioView["positions"][number] | null; onDone: () => void }) {
  const slot = useSlot(400);
  const { run, progress, busy, actor } = useTx();
  const times = useTimes();
  const now = Date.now() / 1000;
  if (neverOpened(m, now)) {
    return (
      <div className="card p-5" data-testid="never-opened">
        <p className="label">Never opened</p>
        <p className="mt-2 text-[15px] leading-relaxed text-soft">
          This market was created but never opened, and its trading time has passed, so it can't open now. Nobody could trade it and it has no result to
          wait for. A market's {CASH} funding is paid when it opens, so none went into this one.
        </p>
      </div>
    );
  }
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
              ? `The rule's conditions for a YES or NO result weren't met. ${
                  m.invalid?.terms === "closing_average" && m.invalid.yes_pays != null
                    ? `Nobody wins: ${settledInvalidWords(m)} ${CASH}, the market's averaged closing price.`
                    : `Every YES and every NO token redeems for 0.50 ${CASH}.`
                }`
              : `Each ${m.outcome.toUpperCase()} token redeems for 1 ${CASH}. ${m.outcome === "yes" ? "NO" : "YES"} tokens are worth nothing.`}
            {m.observation && m.rule_kind === "pyth_price" && m.outcome !== "invalid" && (
              <>
                {" "}
                Decided on the median of three Pyth readings:{" "}
                <span title={m.observation.value_display ?? String(m.observation.value)}>
                  {m.observation.value_display ? feedPrice(m.rule, m.observation.value_display) : m.observation.value}
                </span>
                , published {times.dateTime(m.observation.publish_time)}.
              </>
            )}
            {m.rule_kind === "web_proof" &&
              m.evidence &&
              (m.evidence.challenged
                ? ` A claim of ${m.evidence.claim_outcome.toUpperCase()} was challenged by ${m.evidence.challenge_sightings.length} listed witnesses who saw the opposite ${challengeWhen(webRule(m.rule).mode)}.`
                : !evidenceComplete(m.evidence)
                  ? ` Only ${evidenceBySource(m.evidence).length} of the ${sourcesNeeded(webRule(m.rule))} sources needed showed the claim in time.`
                  : ` Settled on ${evidenceBySource(m.evidence).reduce((a, g) => a + g.sightings.length, 0)} signed witness readings${
                      evidenceBySource(m.evidence).length > 1 ? ` from ${evidenceBySource(m.evidence).length} sources` : ""
                    }, first posted ${times.dateTime(m.evidence.posted_ts)}.`)}
          </p>
        </div>
        <div className="p-5">
          {position && (position.yes > 0 || position.no > 0) ? (
            <>
              <p className="text-soft">
                You hold {fmtShares(position.yes)} YES and {fmtShares(position.no)} NO, worth <span className="num text-ink">{usd(pays)} {CASH}</span>.
              </p>
              <button
                type="button"
                className="btn btn--primary btn--block mt-4"
                disabled={busy || pays === 0}
                onClick={async () => {
                  if (!actor.address) return actor.connect();
                  const r = await run({ type: "redeem", owner: actor.address, market: m, yes: BigInt(position.yes), no: BigInt(position.no) }, { success: `Redeemed ${usd(pays)} ${CASH}` });
                  if (r) onDone();
                }}
              >
                {pays === 0 ? "Nothing to redeem" : `Redeem ${usd(pays)} ${CASH}`}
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
        </div>
      </div>
    );
  }

  if (m.rule_kind === "question") {
    return (
      <div className="card p-5">
        <p className="label">Retired question market</p>
        <p className="mt-1 text-[20px]">Settles INVALID</p>
        <p className="mt-2 text-soft">Votes no longer settle this market, so its rule is INVALID after close. Anyone can settle it now; every YES and NO token then redeems for 0.50 {CASH}.</p>
        <div className="mt-4 grid gap-2">
          <SettleButton m={m} onDone={onDone} label="Settle as INVALID" />
        </div>
      </div>
    );
  }

  if (m.rule_kind === "web_proof") return <WebSettle m={m} onDone={onDone} />;

  // Price and token markets after close.
  const obs = m.observation;
  const rd = m.rule_kind === "pyth_price" ? m.price_readings ?? null : null;
  const allPosted = !!rd && rd.readings.every((r) => r.posted);
  // A price market waits for all three readings and every one of their windows.
  const windowOpen = rd ? !allPosted || rd.readings.some((r) => !r.canonical && slot < r.end_slot) : obs ? slot < obs.challenge_end_slot : false;
  // The program allows INVALID only after the reading window plus its grace period (INVALID_GRACE_SECS) to post one.
  const invalidAt = m.rule_kind === "pyth_price" ? m.close_ts + Number(m.rule.max_delay_secs) + INVALID_GRACE_SECS : Infinity;
  const canInvalid = (!obs || (!!rd && !allPosted)) && now > invalidAt;
  const lastWindow = rd ? Math.max(...rd.readings.filter((r) => r.posted && !r.canonical).map((r) => r.end_slot), 0) : 0;
  const value = obs
    ? m.rule_kind === "pyth_price"
      ? obs.value_display ?? fmtScaled(obs.value, Number(m.rule.expo))
      : tokenAmount(m.rule, obs.value)
    : null;

  return (
    <div className="card p-5">
      <p className="label">After close</p>
      {rd ? (
        <>
          <p className="mt-1 text-[20px]">{allPosted ? `Median of three readings: ${rd.readings[rd.median_index ?? 0].price_display}` : "Readings at close, +30 s and +60 s"}</p>
          <ol className="mt-3 grid gap-1 text-[15px]">
            {rd.readings.map((r, i) => (
              <li key={i} className="flex justify-between gap-3">
                <span className="text-soft">{["At close", "+30 s", "+60 s"][i]}</span>
                <span className="num" style={{ color: allPosted && rd.median_index === i ? "var(--p-ink)" : undefined }}>
                  {r.posted ? `${r.price_display} · ${times.dateTime(r.publish_time)}${r.canonical ? " · final" : slot < r.end_slot ? " · can be replaced" : " · final"}` : now >= r.at ? "waiting for a keeper" : "not yet"}
                </span>
              </li>
            ))}
          </ol>
          <p className="mt-3 text-soft">
            {canInvalid
              ? "A reading never arrived in time. Anyone can settle the market as INVALID."
              : !allPosted
                ? "Each reading is Pyth's first update at or after its time; the market settles on the middle one, so one odd print can't decide it. Anyone can post them: the program checks them, not the sender."
                : windowOpen
                  ? <>An earlier update can still replace a reading for <SlotCountdown until={lastWindow} />.</>
                  : "Every reading is final. Anyone can settle now."}
          </p>
        </>
      ) : obs ? (
        <>
          <p className="mt-1 text-[20px]">Reading posted: {value}</p>
          <p className="mt-2 text-soft">
            Published <When ts={obs.publish_time} />.{" "}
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
        {(!obs || (rd && !allPosted)) && !canInvalid && (
          <button
            type="button"
            className="btn btn--primary btn--block"
            disabled={busy}
            onClick={async () => {
              if (!actor.address) return actor.connect();
              if (await run({ type: "observe", observer: actor.address, market: m }, { success: "Reading posted" })) onDone();
            }}
          >
            {rd ? "Post the next reading" : "Post the reading"}
          </button>
        )}
        {(canInvalid || (obs && !windowOpen)) && <SettleButton m={m} onDone={onDone} />}
      </div>
      {progress && (
        <div className="mt-4">
          <FinalityTimer progress={progress} />
        </div>
      )}
    </div>
  );
}

/** What one undelivered order is, in plain words. Works without the order's details (an older gateway's flat rows). */
export function unclaimedLine(u: PortfolioView["unclaimed"][number]): string {
  const o = u.order;
  const state = o?.state ?? u.state;
  if (!o) return state === "excluded" ? `Refund from batch #${u.batch_id}, on its way to your wallet` : `Order from batch #${u.batch_id}, on its way to your wallet`;
  if (state === "excluded") return `Left out of batch #${u.batch_id}: your ${o.action === "buy" ? CASH : "shares"} come back`;
  if (o.action === "sell") return `Sold ${fmtShares(o.shares)} ${o.side.toUpperCase()}: ${CASH} on its way to your wallet`;
  return `${fmtShares(o.shares)} ${o.side.toUpperCase()} filled, on its way to your wallet`;
}

/** This wallet's cleared-but-undelivered orders, with a Claim now button each. */
export function ClaimList({ m, unclaimed, onDone }: { m: MarketView; unclaimed: PortfolioView["unclaimed"]; onDone: () => void }) {
  const { run, busy, actor } = useTx();
  const mine = unclaimed.filter((u) => u && u.market === m.address);
  if (!mine.length) return null;
  return (
    <div className="card p-5" aria-live="polite">
      <p className="text-[18px]">On its way to you</p>
      <p className="mt-1 text-[14px] text-soft">Keepers deliver cleared orders within seconds. If one hasn't arrived, claim it yourself.</p>
      <ul className="mt-3 grid gap-2">
        {mine.map((u) => {
          const o = u.order;
          return (
            <li key={`${u.batch_id}-${o?.index ?? u.index ?? "?"}`} className="flex items-center justify-between gap-3 border-t border-line pt-2">
              <span className="text-[15px]">
                {unclaimedLine(u)}
                {o && u.price !== null && o.state === "filled" && <span className="text-muted"> · batch #{u.batch_id} at {cents(u.price)}</span>}
              </span>
              {o && (
                <button
                  type="button"
                  className="btn btn--secondary btn--sm shrink-0"
                  disabled={busy}
                  onClick={async () => {
                    if (!actor.address) return actor.connect();
                    const r = await run(
                      { type: "claim", payer: actor.address, market: m, batchId: u.batch_id, index: o.index, owner: o.owner, side: o.side },
                      { success: "Delivered to your wallet" },
                    );
                    if (r) onDone();
                  }}
                >
                  Claim now
                </button>
              )}
            </li>
          );
        })}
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
        <Hint>One {CASH} always makes one YES and one NO token, and a pair always turns back into one {CASH}. Useful for market makers; it never moves the price.</Hint>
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
              if (amt && (await run({ type: "sets", owner: actor.address, market: m, amount: amt, mint: false }, { success: `Pairs turned into ${CASH}` }))) onDone();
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
