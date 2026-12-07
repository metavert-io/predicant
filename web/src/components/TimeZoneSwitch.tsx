import { CaretDown, Check, Clock, MagnifyingGlass } from "@phosphor-icons/react";
import { useEffect, useMemo, useRef, useState } from "react";
import { allZones, fmtTime, UTC, zoneLabel } from "../lib/time";
import { useTimeZone } from "../lib/timezone";

/** How many zones the list shows at once (it narrows as you type). */
const SHOWN = 60;

/**
 * The header's "Times" setting: every time in the app is shown in UTC unless
 * the viewer picks their own zone or any other. A small pill (a clock and the
 * zone's short name) that opens a panel with a searchable list. `compact`:
 * below 400px only the clock shows (the header's wallet buttons need the room);
 * its label still names the zone.
 */
export function TimeZoneSwitch({ compact = false }: { compact?: boolean }) {
  const { zone, setZone, detected } = useTimeZone();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const ref = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const zones = useMemo(() => (open ? allZones() : []), [open]);
  const now = Date.now() / 1000;
  const label = zoneLabel(zone, now);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const q = query.trim().toLowerCase().replace(/\s+/g, "_");
  const matches = q ? zones.filter((z) => z.toLowerCase().includes(q) || zoneLabel(z, now).toLowerCase() === q) : zones;

  const pick = (z: string) => {
    setZone(z);
    setOpen(false);
    setQuery("");
  };

  const choice = (value: string, title: string, hint: string) => (
    <button
      key={value}
      type="button"
      role="radio"
      aria-checked={zone === value}
      onClick={() => pick(value)}
      className="flex w-full items-start gap-3 rounded-md px-3 py-2 text-left transition-colors hover:bg-white/5"
    >
      <span className="mt-1.5 grid h-4 w-4 shrink-0 place-items-center rounded-full border border-white/40">{zone === value && <span className="h-2 w-2 rounded-full bg-accent" />}</span>
      <span className="min-w-0">
        <span className="block break-words text-[15px]">{title}</span>
        <span className="block text-[14px] text-muted">{hint}</span>
      </span>
    </button>
  );

  return (
    <div className="relative" ref={ref}>
      <button
        type="button"
        className={`flex h-9 shrink-0 items-center gap-1.5 rounded-md border border-line px-2.5 text-[14px] max-[399px]:px-2 text-soft transition-colors hover:border-white/25 hover:text-ink ${compact ? "max-[399px]:w-9 max-[399px]:justify-center" : ""}`}
        aria-expanded={open}
        aria-label={`Times shown in ${zone === UTC ? "UTC" : `${zone} (${label})`}. Change`}
        title={zone === UTC ? "Times are in UTC" : `Times are in ${zone}`}
        data-testid="tz-switch"
        onClick={() => {
          setOpen((o) => !o);
          // Straight to the search with a mouse; on a phone the keyboard would cover the list.
          if (window.matchMedia?.("(pointer: fine)").matches) setTimeout(() => search.current?.focus(), 0);
        }}
      >
        <Clock size={16} aria-hidden />
        <span className="hidden text-muted xl:inline">Times:</span>
        <span className={`num whitespace-nowrap ${compact ? "max-[399px]:hidden" : ""}`}>{label}</span>
        <CaretDown size={12} className="max-[399px]:hidden" aria-hidden />
      </button>
      {open && (
        <div className="card absolute right-0 top-11 z-30 w-[320px] p-4 shadow-2xl max-sm:fixed max-sm:inset-x-4 max-sm:top-[64px] max-sm:w-auto" style={{ background: "var(--raised)" }}>
          <p className="text-[16px]">Show times in</p>
          <div className="mt-2 grid gap-1" role="radiogroup" aria-label="Time zone">
            {choice(UTC, "UTC", `The same for everyone; now ${fmtTime(now, UTC)}`)}
            {detected && choice(detected, `Your time (${detected.replace(/_/g, " ")})`, `Now ${fmtTime(now, detected)}`)}
            {zone !== UTC && zone !== detected && choice(zone, zone.replace(/_/g, " "), `Now ${fmtTime(now, zone)}`)}
          </div>
          <div className="hair mt-3 pt-3">
            <label htmlFor="tz-search" className="text-[14px] text-muted">
              Any other time zone
            </label>
            <div className="relative mt-1.5">
              <MagnifyingGlass size={16} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted" aria-hidden />
              <input
                id="tz-search"
                ref={search}
                className="input"
                style={{ paddingLeft: 34 }}
                placeholder="City or region, like Berlin"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && matches.length > 0) pick(matches[0]);
                }}
                autoComplete="off"
                spellCheck={false}
              />
            </div>
            <ul className="mt-2 grid max-h-[240px] list-none gap-0.5 overflow-y-auto overscroll-contain p-0" aria-label="Time zones">
              {matches.slice(0, SHOWN).map((z) => (
                <li key={z}>
                  <button
                    type="button"
                    onClick={() => pick(z)}
                    aria-current={zone === z ? "true" : undefined}
                    className="flex w-full items-baseline justify-between gap-3 rounded-sm px-2 py-1.5 text-left text-[14px] transition-colors hover:bg-white/5"
                    style={zone === z ? { color: "var(--p-accent)" } : undefined}
                  >
                    <span className="min-w-0 break-words">{z.replace(/_/g, " ")}</span>
                    <span className="num flex shrink-0 items-center gap-1 text-[12px] text-muted">
                      {zoneLabel(z, now)}
                      {zone === z && <Check size={12} aria-hidden />}
                    </span>
                  </button>
                </li>
              ))}
              {matches.length === 0 && <li className="px-2 py-1.5 text-[14px] text-muted">No time zone matches.</li>}
              {matches.length > SHOWN && <li className="px-2 py-1.5 text-[13px] text-muted">{matches.length - SHOWN} more: type to narrow the list.</li>}
            </ul>
          </div>
        </div>
      )}
    </div>
  );
}
