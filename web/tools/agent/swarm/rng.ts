/**
 * Small seeded random numbers for the swarm: reproducible in tests, and
 * stable per (agent, market) where an opinion must not change every tick.
 */
import { sha256 } from "@noble/hashes/sha2";

export interface Rng {
  /** Uniform in [0, 1). */
  next(): number;
}

/** sfc32: a fast 128-bit-state generator, good enough for simulation. */
export function sfc32(a: number, b: number, c: number, d: number): Rng {
  return {
    next() {
      a >>>= 0;
      b >>>= 0;
      c >>>= 0;
      d >>>= 0;
      let t = (a + b) | 0;
      a = b ^ (b >>> 9);
      b = (c + (c << 3)) | 0;
      c = (c << 21) | (c >>> 11);
      d = (d + 1) | 0;
      t = (t + d) | 0;
      c = (c + t) | 0;
      return (t >>> 0) / 4294967296;
    },
  };
}

/** A generator seeded from any text (sha256 of it). */
export function rngFrom(seed: string): Rng {
  const h = sha256(new TextEncoder().encode(seed));
  const v = new DataView(h.buffer, h.byteOffset, h.byteLength);
  const r = sfc32(v.getUint32(0), v.getUint32(4), v.getUint32(8), v.getUint32(12));
  for (let i = 0; i < 12; i++) r.next();
  return r;
}

/** One uniform number in [0, 1) fixed by `seed` (the same text always gives the same number). */
export function hashUnit(seed: string): number {
  return rngFrom(seed).next();
}

export const uniform = (r: Rng, lo: number, hi: number) => lo + (hi - lo) * r.next();

/** Standard normal (Box-Muller). */
export function normal(r: Rng): number {
  let u = 0;
  while (u === 0) u = r.next();
  return Math.sqrt(-2 * Math.log(u)) * Math.cos(2 * Math.PI * r.next());
}

/** Lognormal with the given median and log-space sigma. */
export const lognormal = (r: Rng, median: number, sigma: number) => median * Math.exp(sigma * normal(r));

export function pick<T>(r: Rng, xs: readonly T[]): T {
  return xs[Math.floor(r.next() * xs.length) % xs.length];
}

/** Index chosen with probability proportional to its weight; -1 when every weight is 0. */
export function weightedIndex(r: Rng, weights: readonly number[]): number {
  const total = weights.reduce((s, w) => s + Math.max(0, w), 0);
  if (total <= 0) return -1;
  let x = r.next() * total;
  for (let i = 0; i < weights.length; i++) {
    x -= Math.max(0, weights[i]);
    if (x < 0) return i;
  }
  return weights.length - 1;
}

/** Standard normal CDF (Abramowitz-Stegun erf, as in the CLI's market maker). */
export function phi(x: number): number {
  const z = x / Math.SQRT2;
  const t = 1 / (1 + 0.3275911 * Math.abs(z));
  const y = 1 - ((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * Math.exp(-z * z);
  return 0.5 * (1 + (z >= 0 ? y : -y));
}

export const clamp = (x: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, x));
export const logit = (p: number) => Math.log(p / (1 - p));
export const sigmoid = (x: number) => 1 / (1 + Math.exp(-x));
