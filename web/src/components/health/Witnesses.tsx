/**
 * Witnesses and sources: what the hosted witness signed and how fast, how each source site
 * answered, readings that disagreed, and what the keeper saw when it asked witnesses.
 */
import { Link } from "react-router";
import { HealthDetail, isObj, num, numOr, reasonName, section, str, sumGroup } from "../../lib/health";
import { CountBars, n, NotReported, Ok, Panel, Table, td, tdLast, Since } from "./parts";

const pct = (v: number | null) => (v == null ? "–" : `${v < 0.1 && v > 0 ? (v * 100).toFixed(1) : Math.round(v * 100)}%`);
const ms = (v: number | null) => (v == null ? "–" : v >= 1000 ? `${(v / 1000).toFixed(1)} s` : `${Math.round(v)} ms`);
const shortHex = (a: string) => (a.length > 14 ? `${a.slice(0, 6)}…${a.slice(-4)}` : a);

function Signed({ ops }: { ops: unknown }) {
  const attested = sumGroup(ops, "attested");
  const refused = sumGroup(ops, "refused");
  const fetched = sumGroup(ops, "fetched");
  const total = Object.values(attested).reduce((a, b) => a + b, 0);
  return (
    <Panel id="h-signed" title="Readings signed, last 24 hours" note="Each reading is the witness's signed statement of what a page showed: the condition holds, doesn't hold, the page couldn't be read, or couldn't be fetched.">
      <div className="grid gap-6 md:grid-cols-2 [&>*]:min-w-0">
        <div>
          <h4 className="label mb-2">By result{total ? ` (${n(total)} in all)` : ""}</h4>
          <CountBars label="Readings by result" rows={Object.entries(attested).map(([k, v]) => [reasonName(k), v])} empty="No readings were asked for in the last day." />
        </div>
        <div>
          <h4 className="label mb-2">Refused</h4>
          <CountBars label="Refused requests by reason" rows={Object.entries(refused).map(([k, v]) => [reasonName(k), v])} empty="It refused no request." />
          {Object.keys(fetched).length > 0 && (
            <p className="mt-4 text-[14px] text-muted">
              Pages fetched directly: {n(fetched.direct ?? 0)}; through the fallback route: {n(fetched.fallback ?? 0)}.
            </p>
          )}
        </div>
      </div>
    </Panel>
  );
}

function Keys({ ops, now }: { ops: unknown; now: number }) {
  const rows = Object.entries(section(ops, "witnesses"))
    .filter(([, v]) => isObj(v))
    .map(([addr, v]) => {
      const o = v as Record<string, unknown>;
      const refused = isObj(o.refused) ? Object.values(o.refused).reduce<number>((a, b) => a + num(b), 0) : 0;
      return { addr, index: numOr(o.index), attested: num(o.attested), p50: numOr(o.p50_ms), p95: numOr(o.p95_ms), refused, lastOk: numOr(o.last_ok_ts), lastErrTs: numOr(o.last_error_ts), lastErr: str(o.last_error) };
    })
    .sort((a, b) => (a.index ?? 99) - (b.index ?? 99));
  return (
    <Panel id="h-keys" title="Witness keys" note="Time to a signed reading includes waiting for the source site's turn. p50 is the typical time, p95 the slow end, over the last 200 readings.">
      {rows.length === 0 ? (
        <Ok>No witness key has signed anything since the witness started.</Ok>
      ) : (
        <Table caption="Each witness key: readings signed, time to a reading, refusals and last error" head={["Witness", "Signed", "Typical", "Slow end", "Refused", "Last success"]} min={640}>
          {rows.map((r) => {
            const failing = r.lastErrTs != null && (r.lastOk == null || r.lastErrTs > r.lastOk);
            return (
              <tr key={r.addr} className="border-t border-line">
                <th scope="row" className="py-2.5 pr-4 text-left align-top font-normal">
                  <span className="num text-[14px]">{r.index != null ? `#${r.index} ` : ""}</span>
                  <span className="num text-[13px] text-muted">{shortHex(r.addr)}</span>
                  {r.lastErr && <span className={`mt-0.5 block max-w-[36ch] break-words text-[13px] ${failing ? "text-no" : "text-muted"}`}>Last error <Since now={now} ts={r.lastErrTs} never="" />: {r.lastErr}</span>}
                </th>
                <td className={td}>{n(r.attested)}</td>
                <td className={td}>{ms(r.p50)}</td>
                <td className={td}>{ms(r.p95)}</td>
                <td className={`${td} ${r.refused ? "" : "text-muted"}`}>{n(r.refused)}</td>
                <td className={`${tdLast} text-soft`}><Since now={now} ts={r.lastOk} /></td>
              </tr>
            );
          })}
        </Table>
      )}
    </Panel>
  );
}

function Sources({ ops, now }: { ops: unknown; now: number }) {
  const rows = Object.entries(section(ops, "sources"))
    .filter(([, v]) => isObj(v))
    .map(([host, v]) => {
      const o = v as Record<string, unknown>;
      return { host, rh: num(o.requests_hour), eh: num(o.errors_hour), rd: num(o.requests_day), ed: num(o.errors_day), rateDay: numOr(o.error_rate_day), rateHour: numOr(o.error_rate_hour), lastErr: str(o.last_error), lastErrTs: numOr(o.last_error_ts) };
    })
    .sort((a, b) => b.eh - a.eh || b.ed - a.ed || b.rd - a.rd);
  return (
    <Panel id="h-sources" title="Source sites" note="Every fetch the witness made, by site. An error is a failed fetch or an error status from the site.">
      {rows.length === 0 ? (
        <Ok>No source site was fetched in the last day.</Ok>
      ) : (
        <>
          {rows.every((r) => r.eh === 0) && (
            <div className="mb-4">
              <Ok>Every source site answered without errors in the last hour.</Ok>
            </div>
          )}
          <Table caption="Fetches and errors by source site" head={["Site", "Fetches, hour", "Errors, hour", "Fetches, 24 h", "Errors, 24 h"]} min={600}>
            {rows.map((r) => (
              <tr key={r.host} className="border-t border-line">
                <th scope="row" className="py-2.5 pr-4 text-left align-top font-normal">
                  <span className="num text-[14px]">{r.host}</span>
                  {r.lastErr && <span className="mt-0.5 block text-[13px] text-muted">Last error <Since now={now} ts={r.lastErrTs} never="" />: {r.lastErr}</span>}
                </th>
                <td className={td}>{n(r.rh)}</td>
                <td className={`${td} ${(r.rateHour ?? 0) >= 0.1 ? "text-no" : r.eh ? "" : "text-muted"}`}>
                  {n(r.eh)} <span className="text-muted">({pct(r.rateHour)})</span>
                </td>
                <td className={td}>{n(r.rd)}</td>
                <td className={`${tdLast} ${r.ed ? "" : "text-muted"}`}>
                  {n(r.ed)} <span className="text-muted">({pct(r.rateDay)})</span>
                </td>
              </tr>
            ))}
          </Table>
        </>
      )}
    </Panel>
  );
}

const RESULT: Record<string, string> = { holds: "holds", does_not_hold: "does not hold" };

function Disagreements({ ops, now }: { ops: unknown; now: number }) {
  const d = section(ops, "disagreements");
  const last = isObj(d.last) ? d.last : null;
  const reading = last && isObj(last.reading) ? last.reading : null;
  const against = last && Array.isArray(last.against) ? last.against.filter(isObj) : [];
  const day = num(d.day);
  return (
    <Panel id="h-disagree" title="Disagreements" note="Two witness keys read the same page within two minutes and saw opposite results. Markets need several witnesses to agree, so one disagreement doesn't settle anything.">
      {day === 0 ? (
        <Ok>No two witnesses read the same page both ways in the last day.</Ok>
      ) : (
        <div className="grid gap-2 text-[15px]">
          <p>
            <span className="num">{n(num(d.hour))}</span> in the last hour, <span className="num">{n(day)}</span> in the last day.
          </p>
          {last && (
            <p className="text-soft">
              The last one: <span className="num">{str(last.host)}</span>
              {typeof last.ts === "number" ? <>, <Since now={now} ts={last.ts} /></> : ""}. Witness {String(reading?.witness ?? "?")} read &ldquo;{RESULT[str(reading?.result)] ?? str(reading?.result)}&rdquo;
              {reading?.extracted != null ? ` (${String(reading.extracted)})` : ""}
              {against.map((a, i) => (
                <span key={i}>
                  ; witness {String(a.witness ?? "?")} read &ldquo;{RESULT[str(a.result)] ?? str(a.result)}&rdquo;{a.extracted != null ? ` (${String(a.extracted)})` : ""}
                </span>
              ))}
              .
            </p>
          )}
        </div>
      )}
    </Panel>
  );
}

function KeeperView({ ops, now }: { ops: unknown; now: number }) {
  const rows = Object.entries(section(ops, "witnesses"))
    .filter(([, v]) => isObj(v))
    .map(([addr, v]) => {
      const o = v as Record<string, unknown>;
      return { addr, asked: num(o.asked), answered: num(o.answered), failed: num(o.failed), lastOk: numOr(o.last_ok_ts), lastErr: str(o.last_error), lastErrTs: numOr(o.last_error_ts) };
    })
    .sort((a, b) => b.failed - a.failed || b.asked - a.asked);
  return (
    <Panel id="h-asked" title="Asked by the keeper" note="Every witness a web market lists, as the keeper saw it when it asked for readings, including witnesses other people run.">
      {rows.length === 0 ? (
        <Ok>The keeper hasn&apos;t needed a witness since it started.</Ok>
      ) : (
        <Table caption="Witnesses the keeper asked: asked, answered, failed" head={["Witness", "Asked", "Answered", "Gave nothing", "Last answer"]} min={560}>
          {rows.map((r) => (
            <tr key={r.addr} className="border-t border-line">
              <th scope="row" className="py-2.5 pr-4 text-left align-top font-normal">
                <span className="num text-[13px]">{shortHex(r.addr)}</span>
                {r.lastErr && <span className="mt-0.5 block max-w-[36ch] break-words text-[13px] text-muted">Last error <Since now={now} ts={r.lastErrTs} never="" />: {r.lastErr}</span>}
              </th>
              <td className={td}>{n(r.asked)}</td>
              <td className={td}>{n(r.answered)}</td>
              <td className={`${td} ${r.failed ? "text-no" : "text-muted"}`}>{n(r.failed)}</td>
              <td className={`${tdLast} text-soft`}><Since now={now} ts={r.lastOk} /></td>
            </tr>
          ))}
        </Table>
      )}
    </Panel>
  );
}

export function WitnessesSection({ h }: { h: HealthDetail }) {
  const witness = h.processes.find((p) => p.name === "witness");
  const keeper = h.processes.find((p) => p.name === "keeper");
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      {witness?.ops ? (
        <>
          <Signed ops={witness.ops} />
          <Keys ops={witness.ops} now={h.now} />
          <Sources ops={witness.ops} now={h.now} />
          <Disagreements ops={witness.ops} now={h.now} />
        </>
      ) : (
        <Panel id="h-witness" title="Hosted witness">
          <NotReported>{witness ? "The hosted witness runs but doesn't report its activity yet (an older version)." : "No hosted witness reports to this gateway."}</NotReported>
        </Panel>
      )}
      {keeper?.ops ? <KeeperView ops={keeper.ops} now={h.now} /> : null}
      <p className="text-[13px] text-muted">
        Who the witnesses are and what they have signed: <Link className="link" to="/witnesses">Witnesses</Link>. Every site a market reads:{" "}
        <Link className="link" to="/sources">Sources</Link>.
      </p>
    </div>
  );
}
