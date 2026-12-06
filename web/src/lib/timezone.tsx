/**
 * The viewer's time-zone setting: UTC unless they pick another in the header.
 * Kept in the `predicant_tz` cookie for a year; every time on the page reads it
 * through useTimes(), so changing it redraws them all at once.
 */
import { createContext, ReactNode, useCallback, useContext, useMemo, useState } from "react";
import { absTitle, detectZone, fmtDate, fmtDateTime, fmtTime, fromZonedInput as fromInput, normalizeZone, readTzCookie, TimeOptions, toZonedInput as toInput, tzCookie, UTC, utcTitle, zoneLabel } from "./time";

interface TzState {
  zone: string;
  setZone: (zone: string) => void;
  /** The browser's own zone, when it can tell (and it isn't UTC). */
  detected: string | null;
}

const Ctx = createContext<TzState>({ zone: UTC, setZone: () => undefined, detected: null });

function initialZone(): string {
  return typeof document === "undefined" ? UTC : readTzCookie(document.cookie);
}

export function TimeZoneProvider({ children }: { children: ReactNode }) {
  const [zone, set] = useState(initialZone);
  const detected = useMemo(() => detectZone(), []);
  const setZone = useCallback((z: string) => {
    // The checked name, in the page and the cookie alike (the page follows it even where cookies are off).
    const zone = normalizeZone(z) ?? UTC;
    if (typeof document !== "undefined") document.cookie = tzCookie(zone, location.protocol === "https:");
    set(zone);
  }, []);
  const value = useMemo(() => ({ zone, setZone, detected }), [zone, setZone, detected]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useTimeZone(): TzState {
  return useContext(Ctx);
}

export interface Times {
  zone: string;
  /** "UTC", "EST", "GMT+5:30": for labels like "Close time (EST)". */
  label: string;
  dateTime: (ts: number, o?: TimeOptions) => string;
  time: (ts: number, o?: TimeOptions) => string;
  date: (ts: number, o?: TimeOptions) => string;
  /** The UTC time for a hover title, when the zone isn't UTC. */
  title: (ts: number) => string | undefined;
  /** The absolute time (and UTC) for the hover title of a relative time. */
  abs: (ts: number) => string;
}

export function timesFor(zone: string): Times {
  return {
    zone,
    label: zoneLabel(zone),
    dateTime: (ts, o) => fmtDateTime(ts, zone, o),
    time: (ts, o) => fmtTime(ts, zone, o),
    date: (ts, o) => fmtDate(ts, zone, o),
    title: (ts) => utcTitle(ts, zone),
    abs: (ts) => absTitle(ts, zone),
  };
}

/** Formatters in the viewer's zone. */
export function useTimes(): Times {
  const { zone } = useTimeZone();
  return useMemo(() => timesFor(zone), [zone]);
}

const iso = (ts: number) => (Number.isFinite(ts) ? new Date(ts * 1000).toISOString() : undefined);

/**
 * An absolute time in the viewer's zone. Hovering one shown in another zone
 * gives the UTC time.
 */
export function When({ ts, kind = "datetime", className, ...o }: { ts: number; kind?: "datetime" | "time" | "date"; className?: string } & TimeOptions) {
  const t = useTimes();
  const text = kind === "time" ? t.time(ts, o) : kind === "date" ? t.date(ts, o) : t.dateTime(ts, o);
  return (
    <time dateTime={iso(ts)} title={t.title(ts)} className={className}>
      {text}
    </time>
  );
}

/** A relative time ("in 3 h", "2 min ago") whose hover title gives the absolute time. */
export function Rel({ ts, children, className }: { ts: number; children: ReactNode; className?: string }) {
  const t = useTimes();
  return (
    <time dateTime={iso(ts)} title={t.abs(ts)} className={className}>
      {children}
    </time>
  );
}

/** A datetime-local input read and written in the viewer's zone; `ts` is unix seconds (NaN: empty). */
export function ZonedInput({ id, ts, onChange, className = "input input--num" }: { id: string; ts: number; onChange: (ts: number) => void; className?: string }) {
  const { zone } = useTimeZone();
  return <input id={id} type="datetime-local" className={className} value={toInput(ts, zone)} onChange={(e) => onChange(fromInput(e.target.value, zone))} />;
}
