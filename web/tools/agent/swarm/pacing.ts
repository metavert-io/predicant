/**
 * Pacing: one global clock for the whole swarm. It fires every 15-30 s
 * (uniform, mean 22.5 s, so about 160 ticks an hour in all, not per agent).
 * Each tick picks one agent, weighted by its activity level and by whether
 * it is in a session: each agent has 10-60 minute sessions that start at
 * random inside its local active hours, a few to several times a day.
 */
import type { Persona } from "./personas";
import { Rng, rngFrom, uniform, weightedIndex } from "./rng";

export const MIN_GAP_SECS = 15;
export const MAX_GAP_SECS = 30;
/** Weight multiplier for an agent outside its sessions (an occasional off-hours trade). */
export const OFF_SESSION = 0.02;

/** Seconds until the next tick. */
export const nextGap = (r: Rng) => uniform(r, MIN_GAP_SECS, MAX_GAP_SECS);

function poisson(r: Rng, mean: number): number {
  const l = Math.exp(-mean);
  let k = 0;
  let prod = r.next();
  while (prod > l) {
    k++;
    prod *= r.next();
  }
  return k;
}

const DAY_MS = 86_400_000;

/** An agent's sessions, generated a local day at a time from a seed, so they are the same on every restart. */
export class Schedule {
  private days = new Map<number, [number, number][]>();
  constructor(
    private persona: Persona,
    private seed: string,
  ) {}

  /** Sessions [start, end] (ms) that begin on local day `d` (days since the epoch in the agent's time zone). */
  sessions(d: number): [number, number][] {
    let s = this.days.get(d);
    if (s) return s;
    const p = this.persona;
    const r = rngFrom(`${this.seed}|sessions|${p.name}|${d}`);
    const n = poisson(r, p.sessionsPerDay);
    const [h0, h1] = p.activeHours;
    s = [];
    for (let i = 0; i < n; i++) {
      const localStart = d * DAY_MS + uniform(r, h0, h1) * 3_600_000;
      const start = localStart - p.utcOffset * 3_600_000;
      s.push([start, start + uniform(r, p.sessionMinutes[0], p.sessionMinutes[1]) * 60_000]);
    }
    if (this.days.size > 8) this.days.clear();
    this.days.set(d, s);
    return s;
  }

  awake(tMs: number): boolean {
    const d = Math.floor((tMs + this.persona.utcOffset * 3_600_000) / DAY_MS);
    return [d - 1, d].some((x) => this.sessions(x).some(([a, b]) => tMs >= a && tMs < b));
  }
}

export function weights(personas: Persona[], schedules: Schedule[], tMs: number, skip: ReadonlySet<number> = new Set()): number[] {
  return personas.map((p, i) => (skip.has(i) ? 0 : p.activity * (schedules[i].awake(tMs) ? 1 : OFF_SESSION)));
}

/** The agent this tick belongs to (index into personas), or -1 when none can be picked. */
export function pickAgent(r: Rng, personas: Persona[], schedules: Schedule[], tMs: number, skip?: ReadonlySet<number>): number {
  return weightedIndex(r, weights(personas, schedules, tMs, skip));
}
