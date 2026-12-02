import { ShieldCheck } from "@phosphor-icons/react";
import { Link } from "react-router";
import { SEVERITY_COLOR } from "../components/Warnings";
import type { Severity } from "../lib/warnings";

/** Every warning code, its level and what it means (docs/MARKET-POLICY.md has the same list). */
const GUIDE: Array<[string, Severity | "serious or caution", string]> = [
  ["retired_question", "serious", "A retired market decided by votes. It settles INVALID after close."],
  ["controllable_outcome", "serious", "A wallet balance or token supply: whoever controls the account or the token can set the number just before the reading."],
  ["single_witness", "serious", "One witness decides alone."],
  ["no_fault_tolerance", "serious", "Every listed witness has to sign, so any one of them can stall or void the market."],
  ["one_controller_decides", "serious", "Enough witnesses to settle the market share one operator or one server."],
  ["creator_runs_witness", "serious or caution", "The creator runs some of the witnesses (serious when enough to settle the market)."],
  ["witness_slashed", "serious", "A listed witness was caught signing contradictory readings."],
  ["one_controller_can_void", "caution", "One operator or server runs enough witnesses to void or stall the market, not to decide it."],
  ["witness_unregistered", "caution", "A listed witness is no longer registered."],
  ["small_witness_stake", "caution", "The witnesses needed to settle it have staked less than the market holds."],
  ["text_check", "caution", "Decided by words on a page rather than a data feed."],
  ["short_match_text", "caution", "The words it looks for are so short they could appear by accident."],
  ["before_deadline", "caution", "YES if the page shows the result at any moment before close, so an edit or a passing error can count."],
  ["no_observe_after", "caution", "Readings count from opening, so a text check relies on its marker appearing only on a final page (good to know for JSON with a final flag)."],
  ["short_challenge_window", "caution", "Little time to contradict posted evidence."],
  ["volume_check_no_tolerance", "caution", "The check that the token trades enough relied on witnesses with no room for a faulty one."],
  ["unknown_feed", "caution", "A price feed this app doesn't recognise."],
  ["wide_confidence", "caution", "Accepts a fuzzy price reading."],
  ["late_reading_allowed", "caution", "The deciding price may be one published well after close."],
  ["short_grace", "info", "A short outage of the source after close makes it INVALID."],
  ["price_single_moment", "info", "One price at one moment: heavy trading around close can move it."],
  ["high_fee", "info", "High trading fees."],
  ["collateral_not_stablecoin", "caution", "Settled in a token this app doesn't know as a dollar stablecoin."],
  ["thin_liquidity", "info", "Small orders move the price a lot."],
];

export function PolicyPage() {
  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[820px]">
        <p className="label flex items-center gap-2">
          <ShieldCheck size={16} aria-hidden /> Market policy
        </p>
        <h1 className="mt-3 text-[40px] leading-[1.05] sm:text-[56px]">Which markets this app lists</h1>
        <div className="mt-4 grid gap-4 text-[18px] leading-relaxed text-soft">
          <p>
            Anyone can create a market on Predicant and anyone can trade it: the protocol has no admin and no list of approved markets. This page is about something smaller:
            what this app shows you first.
          </p>
          <p>
            Every market gets warnings worked out from its rule and its witnesses' public records. Markets with a <strong className="font-medium text-ink">serious</strong> warning,
            where someone could decide, void or stall the outcome, are left out of the default list and never featured. They are one click away under Show all, and every
            market page shows its warnings before the order ticket matters.
          </p>
          <p>
            On devnet this app lists every market. Its demo witnesses are all run by one operator, so every web market carries a serious warning, and hiding them would hide
            the demo. The warnings still show on each card and market page.
          </p>
          <p>
            This limits what this app promotes. It can't stop anyone creating or trading a market through another app, the CLI or the program directly, and other apps may list
            anything.
          </p>
        </div>
      </header>

      <section className="mt-10 grid gap-6 md:grid-cols-2" aria-label="What we don't promote">
        <div className="card p-5 sm:p-6">
          <h2 className="text-[24px]">Not promoted</h2>
          <ul className="mt-3 grid list-disc gap-2 pl-5 text-[16px] leading-relaxed text-soft">
            <li>Outcomes a participant can control: a wallet balance, a token's supply, a page the creator runs.</li>
            <li>Panels with no room for a faulty witness, or where one operator or server runs enough witnesses to settle.</li>
            <li>Markets whose creator runs enough of the witnesses to settle them.</li>
            <li>Retired kinds that can only settle INVALID.</li>
          </ul>
        </div>
        <div className="card p-5 sm:p-6">
          <h2 className="text-[24px]">Listed, with a caution</h2>
          <ul className="mt-3 grid list-disc gap-2 pl-5 text-[16px] leading-relaxed text-soft">
            <li>Pages that can change: words on a page, or YES if the page ever shows the result before close.</li>
            <li>Short windows to contradict evidence, and stakes small next to the market.</li>
            <li>Loose price rules: wide confidence, late readings, unknown feeds.</li>
          </ul>
        </div>
      </section>

      <section className="card mt-6 p-5 sm:p-6" aria-labelledby="codes">
        <h2 id="codes" className="text-[24px]">
          Every warning
        </h2>
        <ul className="mt-4 grid">
          {GUIDE.map(([code, level, words]) => (
            <li key={code} className="grid gap-1 border-t border-line py-3 sm:grid-cols-[260px_150px_1fr] sm:gap-4">
              <span className="num text-[13px]">{code}</span>
              <span className="text-[14px] font-medium" style={{ color: level === "serious or caution" ? SEVERITY_COLOR.serious : SEVERITY_COLOR[level] }}>
                {level}
              </span>
              <span className="text-[15px] text-soft">{words}</span>
            </li>
          ))}
        </ul>
        <p className="mt-4 text-[14px] text-muted">
          Some risks can't be read from the chain: whether the creator or a trader can influence the real-world event, or whether a page's owner can edit it after the fact.
          Judge those yourself. The same warnings come from the CLI (<span className="num">predicant show</span>) and the gateway's market views. See also the{" "}
          <Link className="link" to="/pilot">
            pilot stats
          </Link>
          .
        </p>
      </section>
    </div>
  );
}
