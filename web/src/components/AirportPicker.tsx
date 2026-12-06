/**
 * Find an airport anywhere in the world by city, country, name or ICAO code,
 * and see its latest METAR report, so the threshold can be a sensible one. The
 * report comes through the gateway (aviationweather.gov can't be read from a
 * browser); without one the picker still works, just without the reading.
 */
import { MagnifyingGlass, Warning } from "@phosphor-icons/react";
import { useState } from "react";
import { Airport, CURATED_AIRPORTS, ICAO, searchAirports } from "../lib/airports";
import { useLoad } from "../lib/data";
import { cToF } from "../lib/pickers";

/** A report older than this is flagged: the airport may not be reporting. */
const STALE_SECS = 3 * 3600;

/** A code typed that isn't in the list. */
const typed = (icao: string): Airport => ({ icao, city: "", country: "", name: "", lat: 0, lon: 0 });

export function AirportPicker({ icao, onAirport }: { icao: string; onAirport: (a: Airport) => void }) {
  const [query, setQuery] = useState("");
  const id = icao.trim().toUpperCase();
  const listed = CURATED_AIRPORTS.find((a) => a.icao === id) ?? null;

  const q = query.trim();
  const matches = searchAirports(q);
  const code = q.toUpperCase();
  const lookup = ICAO.test(code) && !matches.some((a) => a.icao === code) ? code : null;

  const valid = ICAO.test(id);
  const latest = useLoad(valid ? (s) => s.metarReports([id]) : null, [id], { refreshMs: 300_000 });
  const report = latest.data?.reports.find((r) => r.icao === id) ?? null;
  const missing = !!latest.data?.missing.includes(id);
  const noGateway = valid && !latest.loading && !latest.error && latest.data === null;

  const now = Date.now() / 1000;
  const stale = report?.observed_ts != null && now - report.observed_ts > STALE_SECS;

  return (
    <div className="grid min-w-0 gap-3">
      <div className="field">
        <label htmlFor="airport-search">Airport</label>
        <div className="relative">
          <MagnifyingGlass size={16} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted" aria-hidden />
          <input
            id="airport-search"
            className="input"
            style={{ paddingLeft: 34 }}
            placeholder="City, country, airport or ICAO code"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            autoComplete="off"
            spellCheck={false}
          />
        </div>
      </div>

      <ul className="grid max-h-[260px] list-none grid-cols-1 gap-1 overflow-y-auto rounded-md border border-line p-1" aria-label="Airports">
        {lookup && (
          <li>
            <AirportRow a={typed(lookup)} on={lookup === id} onPick={onAirport} />
          </li>
        )}
        {matches.map((a) => (
          <li key={a.icao}>
            <AirportRow a={a} on={a.icao === id} onPick={onAirport} />
          </li>
        ))}
        {!lookup && matches.length === 0 && <li className="px-2 py-2 text-[14px] text-muted">No airport in the list matches. Type its four-letter ICAO code (like LFLL) to use it.</li>}
      </ul>

      {valid && (
        <div className="rounded-md border border-line p-3" aria-live="polite">
          <p className="text-[15px]">
            {listed ? `${listed.name}, ${listed.country}` : (report?.name ?? `Airport ${id}`)}
            <span className="num ml-2 text-[13px] text-muted">{id}</span>
          </p>
          <dl className="mt-2 grid gap-1 text-[14px]">
            <div>
              <dt className="label">Latest report</dt>
              <dd className="num m-0 text-soft">
                {latest.loading && !report && !missing
                  ? "…"
                  : report?.temp_c != null
                    ? `${report.temp_c} °C (${Math.round(cToF(report.temp_c))} °F)${report.observed_ts ? `, ${ago(now - report.observed_ts)}` : ""}`
                    : report
                      ? "No temperature in its latest report"
                      : missing
                        ? `The Aviation Weather Center has no recent report for ${id}.`
                        : noGateway
                          ? "Shown when the app reads through a gateway (the Aviation Weather Center can't be read from a browser). Witnesses read it themselves, so the market works the same."
                          : "Unavailable"}
              </dd>
              {report?.raw && <dd className="num m-0 mt-1 break-all text-[12px] text-muted">{report.raw}</dd>}
            </div>
          </dl>
          {(stale || missing || (report && report.temp_c == null)) && (
            <p className="mt-2 flex items-start gap-1.5 text-[13px]" style={{ color: "var(--warn, var(--no))" }}>
              <Warning size={15} className="mt-0.5 shrink-0" aria-hidden />
              {stale
                ? "Its latest report is more than three hours old: this airport may not be reporting. Witnesses only count a report fetched before the deadline."
                : "A market reads only the latest report, so pick an airport that reports temperature reliably (a large one usually does)."}
            </p>
          )}
        </div>
      )}
    </div>
  );
}

function AirportRow({ a, on, onPick }: { a: Airport; on: boolean; onPick: (a: Airport) => void }) {
  return (
    <button
      type="button"
      aria-pressed={on}
      onClick={() => onPick(a)}
      className="flex w-full items-baseline justify-between gap-3 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-[rgb(255_255_255/.04)]"
      style={{ background: on ? "color-mix(in oklab, var(--p-accent) 10%, transparent)" : undefined }}
    >
      <span className="min-w-0">
        <span className="block truncate text-[14px]" style={{ color: on ? "var(--p-accent)" : undefined }}>
          {a.city ? `${a.city}, ${a.country}` : `Use ${a.icao}`}
        </span>
        <span className="block truncate text-[12px] text-muted">{a.name || "Not in the list: checked against its latest report"}</span>
      </span>
      <span className="num shrink-0 text-[12px] text-muted">{a.icao}</span>
    </button>
  );
}

function ago(secs: number): string {
  if (secs < 90) return "just now";
  if (secs < 5400) return `${Math.round(secs / 60)} min ago`;
  if (secs < 172_800) return `${Math.round(secs / 3600)} h ago`;
  return `${Math.round(secs / 86_400)} days ago`;
}
