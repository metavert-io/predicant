#!/usr/bin/env node
/**
 * Turn the generated medallions (tools/badges/base/<slug>.png, made by
 * generate.mjs and not kept in the repo; the composed images are) into the
 * served badge images and their token metadata:
 *   public/badges/<stem>.png   512x512, the medallion inside its frame:
 *                              bronze, silver or gold for a tier, a thin
 *                              gold hairline for untiered badges
 *   public/badges/<stem>.json  the metadata the token's uri points to
 *
 * No network. Run with tsx (it reads the catalog from src/lib/badges.ts):
 *   npx tsx tools/badges/compose.mjs [--base DIR] [--out DIR]
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import pngjs from "pngjs";
import { allSlots, displayName, stem } from "../../src/lib/badges.ts";

const { PNG } = pngjs;
const here = dirname(fileURLToPath(import.meta.url));
const web = join(here, "..", "..");
const SITE = "https://predicant.metavert.io";
const SIZE = 512;
const C = SIZE / 2;

/** Tier metals: [r, g, b] base colours, lit from the top left. */
const METAL = { bronze: [176, 118, 74], silver: [196, 201, 207], gold: [236, 198, 112] };
const PIPS = { bronze: 1, silver: 2, gold: 3 };
const HAIRLINE = [201, 164, 90]; // --p-accent

function arg(name, fallback) {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : fallback;
}

/** Area-average resample of a premultiplied RGBA image to size x size. */
function resample(src, size) {
  const out = new Float32Array(size * size * 4);
  const sx = src.width / size;
  const sy = src.height / size;
  for (let y = 0; y < size; y++) {
    const y0 = y * sy;
    const y1 = y0 + sy;
    for (let x = 0; x < size; x++) {
      const x0 = x * sx;
      const x1 = x0 + sx;
      let r = 0, g = 0, b = 0, a = 0, w = 0;
      for (let yy = Math.floor(y0); yy < Math.ceil(y1); yy++) {
        const wy = Math.min(yy + 1, y1) - Math.max(yy, y0);
        for (let xx = Math.floor(x0); xx < Math.ceil(x1); xx++) {
          const wx = Math.min(xx + 1, x1) - Math.max(xx, x0);
          const k = wx * wy;
          const i = (yy * src.width + xx) * 4;
          const al = src.data[i + 3] / 255;
          r += src.data[i] * al * k;
          g += src.data[i + 1] * al * k;
          b += src.data[i + 2] * al * k;
          a += al * k;
          w += k;
        }
      }
      const o = (y * size + x) * 4;
      out[o] = r / w;
      out[o + 1] = g / w;
      out[o + 2] = b / w;
      out[o + 3] = a / w;
    }
  }
  return out; // premultiplied, alpha 0..1
}

/** Coverage of a ring between radii r0 and r1 at distance d (1px anti-aliasing). */
const ring = (d, r0, r1) => Math.max(0, Math.min(1, d - r0 + 0.5, r1 - d + 0.5));

/** Paint premultiplied colour `c` (0..255) with coverage `a` over pixel i of `buf`. */
function over(buf, i, c, a) {
  if (a <= 0) return;
  buf[i] = c[0] * a + buf[i] * (1 - a);
  buf[i + 1] = c[1] * a + buf[i + 1] * (1 - a);
  buf[i + 2] = c[2] * a + buf[i + 2] * (1 - a);
  buf[i + 3] = a + buf[i + 3] * (1 - a);
}

export function compose(basePng, tier) {
  const medallionSize = 440;
  const med = resample(basePng, medallionSize);
  const buf = new Float32Array(SIZE * SIZE * 4);
  const off = (SIZE - medallionSize) / 2;
  for (let y = 0; y < medallionSize; y++) {
    for (let x = 0; x < medallionSize; x++) {
      const s = (y * medallionSize + x) * 4;
      const d = ((y + off) * SIZE + x + off) * 4;
      buf.set(med.subarray(s, s + 4), d);
    }
  }
  const light = (-3 * Math.PI) / 4; // top left
  for (let y = 0; y < SIZE; y++) {
    for (let x = 0; x < SIZE; x++) {
      const dx = x + 0.5 - C;
      const dy = y + 0.5 - C;
      const d = Math.hypot(dx, dy);
      const i = (y * SIZE + x) * 4;
      if (!tier) {
        over(buf, i, HAIRLINE, 0.55 * ring(d, 238, 241));
        continue;
      }
      const cov = ring(d, 230, 252);
      if (cov <= 0) continue;
      const base = METAL[tier];
      // Lit from the top left, with a rounded bevel across the ring's width.
      const lit = 0.86 + 0.3 * Math.cos(Math.atan2(dy, dx) - light);
      const t = (d - 230) / 22;
      const bevel = 0.78 + 0.32 * Math.sin(Math.PI * t);
      const edge = ring(d, 230, 232) < 1 || ring(d, 250, 252) < 1 ? 0.6 : 1;
      const k = Math.min(1.35, lit * bevel * edge);
      over(buf, i, base.map((v) => Math.min(255, v * k)), cov);
      // Engraved notches every 15 degrees.
      const ang = ((Math.atan2(dy, dx) * 180) / Math.PI + 360) % 15;
      const notch = Math.max(0, 1 - Math.abs(ang - 7.5) * (d / 57.3) * 0.9) * ring(d, 235, 247);
      over(buf, i, base.map((v) => v * 0.45), 0.6 * notch);
    }
  }
  if (tier) {
    // Tier pips at the bottom of the ring: one, two or three.
    const n = PIPS[tier];
    for (let p = 0; p < n; p++) {
      const a = Math.PI / 2 + ((p - (n - 1) / 2) * 11 * Math.PI) / 180;
      const px = C + 241 * Math.cos(a);
      const py = C + 241 * Math.sin(a);
      for (let y = Math.floor(py - 10); y <= py + 10; y++) {
        for (let x = Math.floor(px - 10); x <= px + 10; x++) {
          const d = Math.hypot(x + 0.5 - px, y + 0.5 - py);
          const i = (y * SIZE + x) * 4;
          over(buf, i, [12, 10, 8], Math.max(0, Math.min(1, 8.5 - d)));
          over(buf, i, [255, 247, 225], Math.max(0, Math.min(1, 5.5 - d)));
        }
      }
    }
  }
  const png = new PNG({ width: SIZE, height: SIZE });
  for (let i = 0; i < SIZE * SIZE; i++) {
    const a = buf[i * 4 + 3];
    png.data[i * 4] = a > 0 ? Math.round(Math.min(255, buf[i * 4] / a)) : 0;
    png.data[i * 4 + 1] = a > 0 ? Math.round(Math.min(255, buf[i * 4 + 1] / a)) : 0;
    png.data[i * 4 + 2] = a > 0 ? Math.round(Math.min(255, buf[i * 4 + 2] / a)) : 0;
    png.data[i * 4 + 3] = Math.round(a * 255);
  }
  return PNG.sync.write(png, { colorType: 6 });
}

/** What each tier asked for (the gateway's thresholds, badges.rs REGULAR_TIERS and HIGH_ROLLER_TIERS). */
const TIER_TEXT = {
  "regular-bronze": "Had 10 orders filled.",
  "regular-silver": "Had 50 orders filled.",
  "regular-gold": "Had 250 orders filled.",
  "high-roller-bronze": "Traded $100 in filled orders.",
  "high-roller-silver": "Traded $1,000 in filled orders.",
  "high-roller-gold": "Traded $10,000 in filled orders.",
};

export function metadata(entry, tier) {
  const s = stem(entry.slug, tier);
  const image = `${SITE}/badges/${s}.png`;
  return {
    name: `Predicant ${displayName({ name: entry.name, tier })}`,
    symbol: "PBADGE",
    description: `${TIER_TEXT[s] ?? entry.description} A Predicant badge: it stays in the wallet that earned it and can't be sold or sent on.`,
    image,
    external_url: `${SITE}/#/rewards`,
    attributes: [
      { trait_type: "Badge", value: entry.name },
      { trait_type: "Tier", value: tier ? tier[0].toUpperCase() + tier.slice(1) : "None" },
      { trait_type: "Proof", value: entry.proof === "on-chain" ? "On-chain" : "Attested" },
      { trait_type: "Transferable", value: "No" },
    ],
    properties: { category: "image", files: [{ uri: image, type: "image/png" }] },
  };
}

function main() {
  const baseDir = arg("--base", join(here, "base"));
  const outDir = arg("--out", join(web, "public", "badges"));
  mkdirSync(outDir, { recursive: true });
  let images = 0;
  for (const { entry, tier } of allSlots()) {
    const s = stem(entry.slug, tier);
    writeFileSync(join(outDir, `${s}.json`), JSON.stringify(metadata(entry, tier), null, 2) + "\n");
    const src = join(baseDir, `${entry.slug}.png`);
    if (!existsSync(src)) {
      console.log(`${s}: metadata only (no ${entry.slug}.png yet; run generate.mjs)`);
      continue;
    }
    writeFileSync(join(outDir, `${s}.png`), compose(PNG.sync.read(readFileSync(src)), tier));
    images++;
  }
  console.log(`${images} images and ${allSlots().length} metadata files in ${outDir}`);
}

main();
