import { describe, expect, it } from "vitest";
import { nextFriday } from "./mandate";
import {
  absTitle,
  allZones,
  dayChip,
  dayKey,
  dayLong,
  fmtDate,
  fmtDateTime,
  fmtTime,
  fromZonedInput,
  nextDays,
  normalizeZone,
  readTzCookie,
  toZonedInput,
  tzCookie,
  utcTitle,
  zoneName,
} from "./time";

const at = (iso: string) => Date.parse(iso) / 1000;
const NOW = at("2026-12-04T00:00:00Z");
const NY = "America/New_York";
const IN = "Asia/Kolkata";

describe("times in a zone", () => {
  it("UTC is 24-hour and says UTC", () => {
    expect(fmtTime(at("2026-12-05T21:00:00Z"), "UTC")).toBe("21:00 UTC");
    expect(fmtTime(at("2026-12-05T07:05:09Z"), "UTC", { seconds: true })).toBe("07:05:09 UTC");
    expect(fmtDateTime(at("2026-12-05T21:00:00Z"), "UTC", { now: NOW })).toBe("Dec 5, 21:00 UTC");
    expect(fmtDateTime(at("2026-12-05T00:00:00Z"), "UTC", { now: NOW, weekday: true })).toBe("Sat Dec 5, 00:00 UTC");
  });

  it("New York is 12-hour with EST or EDT", () => {
    expect(fmtTime(at("2026-12-05T21:00:00Z"), NY)).toBe("4:00 PM EST");
    expect(fmtTime(at("2026-07-05T16:30:00Z"), NY)).toBe("12:30 PM EDT");
    expect(fmtTime(at("2026-12-05T05:00:00Z"), NY)).toBe("12:00 AM EST");
    // The day is New York's: 01:30 UTC on the 2nd is still the 1st there.
    expect(fmtDateTime(at("2026-12-06T01:30:00Z"), NY, { now: NOW, weekday: true })).toBe("Sat Dec 5, 8:30 PM EST");
  });

  it("Kolkata has no common abbreviation: the offset, half hour included", () => {
    expect(zoneName(NOW, IN)).toBe("GMT+5:30");
    expect(fmtTime(at("2026-12-05T21:00:00Z"), IN)).toBe("2:30 AM GMT+5:30");
    expect(fmtDateTime(at("2026-12-05T21:00:00Z"), IN, { now: NOW })).toBe("Dec 6, 2:30 AM GMT+5:30");
  });

  it("names Europe's zones too", () => {
    expect(zoneName(NOW, "Europe/Berlin")).toBe("CET");
    expect(zoneName(at("2026-07-01T00:00:00Z"), "Europe/Berlin")).toBe("CEST");
    expect(zoneName(NOW, "UTC")).toBe("UTC");
  });

  it("shows the year only when it isn't this one, in the zone", () => {
    expect(fmtDate(at("2026-12-31T12:00:00Z"), "UTC", { now: NOW })).toBe("Dec 31");
    expect(fmtDate(at("2027-01-02T12:00:00Z"), "UTC", { now: NOW })).toBe("Jan 2 2027");
    expect(fmtDate(at("2026-12-31T12:00:00Z"), "UTC", { now: NOW, year: "always" })).toBe("Dec 31 2026");
    // 2027-01-01 01:30 UTC is still 2026 in New York, and already 2027 in Kolkata.
    const ts = at("2027-01-01T01:30:00Z");
    expect(fmtDateTime(ts, "UTC", { now: NOW })).toBe("Jan 1 2027, 01:30 UTC");
    expect(fmtDateTime(ts, NY, { now: NOW, weekday: true })).toBe("Thu Dec 31, 8:30 PM EST");
    expect(fmtDateTime(ts, IN, { now: NOW })).toBe("Jan 1 2027, 7:00 AM GMT+5:30");
    // The current year is judged in the zone too: at 2026-12-31 22:00 UTC it is already 2027 in Kolkata.
    expect(fmtDate(at("2027-01-01T12:00:00Z"), IN, { now: at("2026-12-31T22:00:00Z") })).toBe("Jan 1");
    expect(fmtDate(at("2027-01-01T12:00:00Z"), NY, { now: at("2026-12-31T22:00:00Z") })).toBe("Jan 1 2027");
  });

  it("hover titles give UTC for any other zone, and the absolute time for relative ones", () => {
    const ts = at("2026-12-05T21:00:00Z");
    expect(utcTitle(ts, "UTC")).toBeUndefined();
    expect(utcTitle(ts, NY)).toBe("Sat Dec 5 2026, 21:00 UTC");
    expect(absTitle(ts, "UTC")).toBe("Sat Dec 5 2026, 21:00 UTC");
    expect(absTitle(ts, IN)).toBe("Sun Dec 6 2026, 2:30 AM GMT+5:30 (Sat Dec 5 2026, 21:00 UTC)");
  });
});

describe("days and inputs in a zone", () => {
  it("today turns over at the zone's midnight", () => {
    const ts = at("2026-12-04T02:00:00Z");
    expect(dayKey(ts, "UTC")).toBe("2026-12-04");
    expect(dayKey(ts, NY)).toBe("2026-12-03");
    expect(dayKey(at("2026-12-03T19:00:00Z"), IN)).toBe("2026-12-04");
    expect(nextDays("2026-12-30", 4)).toEqual(["2026-12-30", "2026-12-31", "2027-01-01", "2027-01-02"]);
    expect(dayChip("2026-12-07")).toBe("Mon 7");
    expect(dayLong("2027-02-26")).toBe("Fri Feb 26, 2027");
  });

  it("reads and writes datetime-local values in the zone", () => {
    const ts = at("2026-12-08T00:00:00Z");
    expect(toZonedInput(ts, "UTC")).toBe("2026-12-08T00:00");
    expect(toZonedInput(ts, NY)).toBe("2026-12-07T19:00");
    expect(toZonedInput(ts, IN)).toBe("2026-12-08T05:30");
    for (const z of ["UTC", NY, IN, "Australia/Lord_Howe", "America/St_Johns"]) expect(fromZonedInput(toZonedInput(ts, z), z), z).toBe(ts);
    expect(fromZonedInput("2026-07-01T12:00", NY)).toBe(at("2026-07-01T16:00:00Z"));
    expect(fromZonedInput("", "UTC")).toBeNaN();
    expect(fromZonedInput("tomorrow", "UTC")).toBeNaN();
    expect(toZonedInput(NaN, "UTC")).toBe("");
    // 02:30 on the spring-forward day doesn't exist in New York: it lands just after the change.
    expect(toZonedInput(fromZonedInput("2026-03-08T02:30", NY), NY)).toBe("2026-03-08T03:30");
  });

  it("finds the coming Friday 17:00 in the zone", () => {
    expect(nextFriday(new Date("2026-12-02T12:00:00Z"), "UTC").toISOString()).toBe("2026-12-04T17:00:00.000Z");
    expect(nextFriday(new Date("2026-12-02T12:00:00Z"), NY).toISOString()).toBe("2026-12-04T22:00:00.000Z");
    // Friday 18:00 UTC is past 17:00 in UTC (next week) but not yet in New York (13:00 there).
    expect(nextFriday(new Date("2026-12-04T18:00:00Z"), "UTC").toISOString()).toBe("2026-12-11T17:00:00.000Z");
    expect(nextFriday(new Date("2026-12-04T18:00:00Z"), NY).toISOString()).toBe("2026-12-04T22:00:00.000Z");
    expect(nextFriday(new Date("2026-12-04T12:00:00Z"), IN).toISOString()).toBe("2026-12-11T11:30:00.000Z");
  });
});

describe("the time-zone cookie", () => {
  it("reads a saved zone and checks it", () => {
    expect(readTzCookie("predicant_tz=America%2FNew_York")).toBe(NY);
    expect(readTzCookie("a=1; predicant_tz=Asia/Kolkata; b=2")).toBe(IN);
    expect(readTzCookie("predicant_tz=UTC")).toBe("UTC");
    expect(readTzCookie("predicant_tz=utc")).toBe("UTC");
    expect(readTzCookie("predicant_tz=Etc%2FUTC")).toBe("UTC");
  });

  it("falls back to UTC when it is missing or not a zone", () => {
    expect(readTzCookie("")).toBe("UTC");
    expect(readTzCookie(null)).toBe("UTC");
    expect(readTzCookie("other_tz=Asia/Kolkata")).toBe("UTC");
    expect(readTzCookie("predicant_tz=Mars%2FOlympus_Mons")).toBe("UTC");
    expect(readTzCookie("predicant_tz=%E0%A4%A")).toBe("UTC");
    expect(readTzCookie("predicant_tz=<script>")).toBe("UTC");
    expect(readTzCookie(`predicant_tz=${"A".repeat(100)}`)).toBe("UTC");
    expect(normalizeZone(42)).toBeNull();
  });

  it("keeps a zone for a year, Secure on https", () => {
    expect(tzCookie(NY, false)).toBe("predicant_tz=America%2FNew_York; path=/; max-age=31536000; SameSite=Lax");
    expect(tzCookie("UTC", true)).toBe("predicant_tz=UTC; path=/; max-age=31536000; SameSite=Lax; Secure");
    expect(tzCookie("Not/AZone", true)).toBe("predicant_tz=UTC; path=/; max-age=31536000; SameSite=Lax; Secure");
  });

  it("lists every zone, UTC first", () => {
    const zones = allZones();
    expect(zones[0]).toBe("UTC");
    expect(zones).toContain(NY);
    expect(zones).toContain(IN);
    expect(zones.filter((z) => z === "UTC")).toHaveLength(1);
  });
});

describe("zone names", () => {
  it("uses today's names for renamed zones", () => {
    expect(normalizeZone("Asia/Calcutta")).toBe(IN);
    expect(normalizeZone("Europe/Kiev")).toBe("Europe/Kyiv");
    expect(normalizeZone("america/new_york")).toBe(NY);
    expect(allZones()).not.toContain("Asia/Calcutta");
  });
});
