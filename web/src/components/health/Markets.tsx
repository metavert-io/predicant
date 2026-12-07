/** Markets and settlement: the deadline watchdog's findings by rule, price readings still missing, and the money checks. */
import { Finding, HealthDetail, ago } from "../../lib/health";
import { clock, LevelIcon, MarketLink, n, NotReported, Ok, Panel, Stats, Since } from "./parts";
import { Stat } from "../bits";
import { useTimeZone } from "../../lib/timezone";

const READING = ["at close", "at close + 30 s", "at close + 60 s"];

const RULES: Array<{ key: keyof Omit<NonNullable<HealthDetail["deadlines"]>, "checked_ts">; title: string; ok: string }> = [
  { key: "price_readings", title: "Price readings", ok: "Every price market that closed has its readings." },
  { key: "web_evidence", title: "Web evidence", ok: "Every web market that closed has its evidence posted." },
  { key: "batches_overdue", title: "Batches cleared", ok: "Every closed batch was cleared within a minute." },
  { key: "undelivered", title: "Orders delivered", ok: "Every cleared order was delivered." },
  { key: "unsettled", title: "Markets settled", ok: "Every market that closed more than ten minutes ago has settled." },
];

function FindingRow({ f }: { f: Finding }) {
  return (
    <li className="flex gap-3 py-2">
      <LevelIcon level={f.level} />
      <p className="text-[15px] leading-relaxed">
        {f.text}{" "}
        {f.market && (
          <MarketLink address={f.market}>
            <span className="whitespace-nowrap">Open the market</span>
          </MarketLink>
        )}
      </p>
    </li>
  );
}

function Deadlines({ h }: { h: HealthDetail }) {
  const { zone } = useTimeZone();
  const d = h.deadlines;
  if (!d) {
    // An older gateway: only the closed-but-unsettled list.
    return (
      <Panel id="h-deadlines" title="Closed, not settled" note="This gateway reports only markets that closed without settling.">
        {h.markets.overdue.length === 0 ? (
          <Ok>Every market that closed more than ten minutes ago has settled.</Ok>
        ) : (
          <ul className="grid">
            {h.markets.overdue.map((m) => (
              <li key={m.address} className="flex gap-3 border-t border-line py-3 first:border-t-0 first:pt-0">
                <LevelIcon level={m.invalid_possible ? "critical" : "warning"} />
                <span className="text-[15px]">
                  <MarketLink address={m.address} title={m.title} />
                  <span className={`mt-1 block text-[14px] ${m.invalid_possible ? "text-no" : "text-muted"}`}>
                    Closed {ago(m.late_secs)} ago{m.invalid_possible ? "; its readings are missing and anyone can settle it INVALID." : "."}
                  </span>
                </span>
              </li>
            ))}
          </ul>
        )}
      </Panel>
    );
  }
  // A live-test market's late deadline is a note (level info), not lateness.
  const late = RULES.reduce((a, r) => a + d[r.key].filter((f) => f.level !== "info").length, 0);
  const tests = RULES.reduce((a, r) => a + d[r.key].length, 0) - late;
  return (
    <Panel
      id="h-deadlines"
      title="Deadlines"
      note="After a market closes it needs its readings or evidence, its batches cleared, its orders delivered and a settlement. Each rule below says whether any market is running late."
      aside={<span className="text-[13px] text-muted">Checked at {clock(d.checked_ts, zone)}</span>}
    >
      {late === 0 && (
        <div className="mb-4">
          <Ok>Every market is on schedule{tests > 0 ? ", apart from the live tests' own markets listed below" : ""}.</Ok>
        </div>
      )}
      <ul className="grid">
        {RULES.map((r) => {
          const list = d[r.key];
          return (
            <li key={r.key} className="grid gap-1 border-t border-line py-3 first:border-t-0 sm:grid-cols-[200px_1fr] sm:gap-4">
              <span className="flex items-center gap-2 text-[15px] font-medium">
                <span className={`inline-block h-2 w-2 rounded-full ${list.every((f) => f.level === "info") ? "bg-yes" : list.some((f) => f.level === "critical") ? "bg-no" : "bg-accent"}`} aria-hidden />
                {r.title}
              </span>
              {list.length === 0 ? (
                <span className="text-[15px] text-soft">{r.ok}</span>
              ) : (
                <ul className="-my-2">
                  {list.map((f, i) => (
                    <FindingRow key={`${f.kind}:${f.market}:${i}`} f={f} />
                  ))}
                </ul>
              )}
            </li>
          );
        })}
      </ul>
    </Panel>
  );
}

function MissingReadings({ h }: { h: HealthDetail }) {
  const { zone } = useTimeZone();
  const list = h.markets.missing_readings;
  return (
    <Panel
      id="h-readings"
      title="Missing price readings"
      note="A price market settles from three Pyth readings: at close, 30 s and 60 s later. The keeper can post a late one from Pyth's history until the market's grace period ends; after that anyone can settle it INVALID."
    >
      {list == null ? (
        <NotReported>This gateway doesn&apos;t report missing readings yet.</NotReported>
      ) : list.length === 0 ? (
        <Ok>No price market is missing a reading.</Ok>
      ) : (
        <ul className="grid">
          {list.map((m) => {
            const past = m.invalid_from != null && h.now >= m.invalid_from;
            return (
              <li key={m.address} className="flex gap-3 border-t border-line py-3 first:border-t-0 first:pt-0">
                <LevelIcon level={m.test_market ? "info" : past ? "critical" : "warning"} />
                <span className="text-[15px]">
                  <MarketLink address={m.address} title={m.title} />
                  <span className="mt-1 block text-[14px] text-soft">
                    Missing the reading{m.missing.length === 1 ? "" : "s"} {m.missing.map((i) => READING[i] ?? `#${i}`).join(" and ") || "(which one isn't reported)"}.
                  </span>
                  <span className={`mt-0.5 block text-[14px] ${past ? "text-no" : "text-muted"}`}>
                    {m.invalid_from == null
                      ? "It can still be posted."
                      : past
                        ? "The grace period is over: anyone can settle it INVALID."
                        : `The keeper can still post ${m.missing.length === 1 ? "it" : "them"} for ${ago(m.invalid_from - h.now)} (until ${clock(m.invalid_from, zone)}).`}
                  </span>
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </Panel>
  );
}

function MoneyChecks({ h }: { h: HealthDetail }) {
  const m = h.money_checks;
  return (
    <Panel
      id="h-money"
      title="Money checks"
      note="On live chain data, every market's vault must hold at least what it owes, and before settlement its balance must match the market's own books. Each pass (about every 75 seconds) checks as many markets as fit in one spare request, unsettled ones first, moving on to the next ones each pass. A check has to fail twice in a row before it shows here."
      aside={m?.checked_ts ? <span className="text-[13px] text-muted">Checked <Since now={h.now} ts={m.checked_ts} /></span> : undefined}
    >
      {!m ? (
        <NotReported>This gateway doesn&apos;t run money checks yet.</NotReported>
      ) : (
        <>
          <Stats>
            <Stat
              label="Markets checked, last pass"
              value={n(m.markets_checked)}
              sub={m.markets_unchecked ? `of ${n(m.markets_checked + m.markets_unchecked)}; the next pass takes the next ones` : "all of them"}
            />
            <Stat label="Checks run" value={n(m.checks_total)} sub="each pass" />
            <Stat label="Failing" value={<span className={m.failures.length ? "text-no" : ""}>{m.failures.length}</span>} sub="twice in a row" />
            <Stat label="Waiting for a second look" value={m.pending} sub="failed once" />
          </Stats>
          <div className="mt-5">
            {m.failures.length === 0 ? (
              <Ok>{m.markets_checked === 0 ? "No market has been checked yet; the first pass runs within a minute of a restart." : "Every checked vault holds at least what it owes, and matches its market's books."}</Ok>
            ) : (
              <ul className="grid">
                {m.failures.map((f, i) => (
                  <li key={`${f.market}:${f.check}:${i}`} className="flex gap-3 border-t border-line py-3 first:border-t-0 first:pt-0">
                    <LevelIcon level={f.level} />
                    <span className="text-[15px]">
                      {f.text}{" "}
                      <MarketLink address={f.market}>
                        <span className="whitespace-nowrap">Open the market</span>
                      </MarketLink>
                      <span className="num mt-1 block text-[13px] text-muted">
                        expected {f.expected}, found {f.found} (base units)
                      </span>
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </>
      )}
    </Panel>
  );
}

export function MarketsSection({ h }: { h: HealthDetail }) {
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      <Deadlines h={h} />
      <MissingReadings h={h} />
      <MoneyChecks h={h} />
    </div>
  );
}
