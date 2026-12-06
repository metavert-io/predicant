/**
 * Find a weather station by city, by your location, near another station, or
 * by its code, and see what it reads now and what's forecast, so the
 * threshold can be a sensible one.
 */
import { MagnifyingGlass, NavigationArrow, Warning } from "@phosphor-icons/react";
import { useState } from "react";
import {
  CURATED_STATIONS,
  cToF,
  nwsLatestUrl,
  nwsPointUrl,
  nwsStationUrl,
  parseForecastHigh,
  parseLatest,
  parseNwsStation,
  parseNwsStations,
  parsePoint,
  searchStations,
  Station,
} from "../lib/pickers";
import { useJson } from "../lib/usejson";
import { Rel } from "../lib/timezone";

const CODE = /^[A-Za-z0-9]{3,5}$/;

/** A latest report older than this is flagged: the station may not be reporting. */
const STALE_SECS = 3 * 3600;

export function StationPicker({ station, onStation }: { station: string; onStation: (s: Station) => void }) {
  const [query, setQuery] = useState("");
  // Where "Near me" or "Stations near this one" was asked from.
  const [near, setNear] = useState<{ lat: number; lon: number; label: string } | null>(null);
  const [geoError, setGeoError] = useState<string | null>(null);

  const id = station.trim().toUpperCase();
  const curated = CURATED_STATIONS.find((s) => s.id === id) ?? null;
  // Stations not in the list: the Weather Service's own record (name, location).
  const record = useJson(CODE.test(id) && !curated ? nwsStationUrl(id) : null, parseNwsStation);
  const sel: Station | null = curated ?? record.data;

  const latest = useJson(CODE.test(id) ? nwsLatestUrl(id) : null, parseLatest);
  const point = useJson(sel ? nwsPointUrl(sel.lat, sel.lon) : null, parsePoint);
  const forecast = useJson(point.data?.forecast ?? null, parseForecastHigh);

  const nearPoint = useJson(near ? nwsPointUrl(near.lat, near.lon) : null, parsePoint);
  const nearby = useJson(nearPoint.data?.stations ? `${nearPoint.data.stations}?limit=12` : null, parseNwsStations);

  const q = query.trim();
  const matches = near ? (nearby.data ?? []) : searchStations(q);
  // A code typed that isn't in the list: offer to look it up.
  const lookup = !near && CODE.test(q) && !matches.some((s) => s.id === q.toUpperCase()) ? q.toUpperCase() : null;
  const lookedUp = useJson(lookup ? nwsStationUrl(lookup) : null, parseNwsStation);

  function nearMe() {
    setGeoError(null);
    if (!navigator.geolocation) return setGeoError("This browser can't share its location.");
    navigator.geolocation.getCurrentPosition(
      (p) => setNear({ lat: p.coords.latitude, lon: p.coords.longitude, label: "you" }),
      () => setGeoError("Location wasn't shared. Search by city instead."),
      { timeout: 10_000, maximumAge: 600_000 },
    );
  }

  const now = Date.now() / 1000;
  const reading = latest.data;
  const stale = reading && now - reading.ts > STALE_SECS;

  return (
    <div className="grid min-w-0 gap-3">
      <div className="flex flex-wrap items-end gap-2">
        <div className="field min-w-[220px] flex-1">
          <label htmlFor="station-search">Weather station</label>
          <div className="relative">
            <MagnifyingGlass size={16} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted" aria-hidden />
            <input
              id="station-search"
              className="input"
              style={{ paddingLeft: 34 }}
              placeholder="City, airport or station code"
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setNear(null);
              }}
              autoComplete="off"
              spellCheck={false}
            />
          </div>
        </div>
        <button type="button" className="btn btn--secondary btn--sm" onClick={nearMe}>
          <NavigationArrow size={15} aria-hidden /> Near me
        </button>
      </div>
      {geoError && <p className="text-[13px] text-muted">{geoError}</p>}
      {near && (
        <p className="flex flex-wrap items-baseline gap-2 text-[13px] text-muted">
          Stations nearest {near.label}, from the Weather Service.
          <button type="button" className="link" onClick={() => setNear(null)}>
            Back to the city list
          </button>
        </p>
      )}

      <ul className="grid max-h-[260px] list-none grid-cols-1 gap-1 overflow-y-auto rounded-md border border-line p-1" aria-label="Stations">
        {near && (nearPoint.loading || nearby.loading) && <li className="px-2 py-2 text-[14px] text-muted">Finding stations…</li>}
        {near && (nearPoint.error || nearby.error) && (
          <li className="px-2 py-2 text-[14px]" style={{ color: "var(--no)" }}>
            Couldn't list nearby stations ({nearPoint.error ?? nearby.error}). The Weather Service covers the US only.
          </li>
        )}
        {lookup && (
          <li>
            {lookedUp.data ? (
              <StationRow s={lookedUp.data} on={lookedUp.data.id === id} onPick={onStation} />
            ) : (
              <p className="px-2 py-2 text-[14px] text-muted">{lookedUp.loading ? `Looking up ${lookup}…` : `The Weather Service has no station ${lookup}.`}</p>
            )}
          </li>
        )}
        {matches.map((s) => (
          <li key={s.id}>
            <StationRow s={s} on={s.id === id} onPick={onStation} />
          </li>
        ))}
        {!near && !lookup && matches.length === 0 && <li className="px-2 py-2 text-[14px] text-muted">No city in the list matches. Type a station code (like KTEB) to look it up.</li>}
      </ul>

      {CODE.test(id) && (
        <div className="rounded-md border border-line p-3" aria-live="polite">
          <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
            <p className="text-[15px]">
              {sel?.name ?? (record.loading ? "Looking up the station…" : record.error ? `The Weather Service has no station ${id}.` : id)}
              <span className="num ml-2 text-[13px] text-muted">{id}</span>
            </p>
            {sel && (
              <button type="button" className="link text-[13px]" onClick={() => setNear({ lat: sel.lat, lon: sel.lon, label: sel.id })}>
                Stations near this one
              </button>
            )}
          </div>
          <dl className="mt-2 grid gap-1 text-[14px] sm:grid-cols-2">
            <div>
              <dt className="label">Latest reading</dt>
              <dd className="num m-0 text-soft">
                {latest.loading
                  ? "…"
                  : reading?.celsius != null
                    ? <>
                        {reading.celsius.toFixed(1)} °C ({cToF(reading.celsius).toFixed(1)} °F), <Rel ts={reading.ts}>{ago(now - reading.ts)}</Rel>
                      </>
                    : reading
                      ? <>
                          No temperature in its report of <Rel ts={reading.ts}>{ago(now - reading.ts)}</Rel>
                        </>
                      : "Unavailable"}
              </dd>
            </div>
            <div>
              <dt className="label">Forecast high</dt>
              <dd className="num m-0 text-soft">
                {forecast.data ? `${forecast.data.name}: ${Math.round(forecast.data.fahrenheit)} °F (${((forecast.data.fahrenheit - 32) / 1.8).toFixed(1)} °C)` : point.loading || forecast.loading ? "…" : "Unavailable"}
              </dd>
            </div>
          </dl>
          {(stale || (reading && reading.celsius == null)) && (
            <p className="mt-2 flex items-start gap-1.5 text-[13px]" style={{ color: "var(--warn, var(--no))" }}>
              <Warning size={15} className="mt-0.5 shrink-0" aria-hidden />
              {reading?.celsius == null
                ? "Its latest report has no temperature. A market reads only the latest report, so pick a station that reports temperature reliably (an airport usually does)."
                : "Its latest report is more than three hours old: this station may not be reporting. Witnesses only count a report fetched before the deadline."}
            </p>
          )}
        </div>
      )}
    </div>
  );
}

function StationRow({ s, on, onPick }: { s: Station; on: boolean; onPick: (s: Station) => void }) {
  return (
    <button
      type="button"
      aria-pressed={on}
      onClick={() => onPick(s)}
      className="flex w-full items-baseline justify-between gap-3 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-[rgb(255_255_255/.04)]"
      style={{ background: on ? "color-mix(in oklab, var(--p-accent) 10%, transparent)" : undefined }}
    >
      <span className="min-w-0">
        <span className="block truncate text-[14px]" style={{ color: on ? "var(--p-accent)" : undefined }}>
          {s.city || s.name}
        </span>
        {s.city && <span className="block truncate text-[12px] text-muted">{s.name}</span>}
      </span>
      <span className="num shrink-0 text-[12px] text-muted">{s.id}</span>
    </button>
  );
}

function ago(secs: number): string {
  if (secs < 90) return "just now";
  if (secs < 5400) return `${Math.round(secs / 60)} min ago`;
  if (secs < 172_800) return `${Math.round(secs / 3600)} h ago`;
  return `${Math.round(secs / 86_400)} days ago`;
}
