#!/usr/bin/env node
/**
 * Generate one medallion per badge with OpenAI's image API, into
 * tools/badges/base/<slug>.png (tiers share a medallion; compose.mjs adds the
 * bronze, silver and gold frames). The shared style prompt takes its colours
 * from the site's CSS variables (src/styles.css), so the art matches the app.
 *
 * Run (the key comes from the Keychain and is never printed):
 *   secret exec OPENAI_API_KEY=stapledon/OPENAI_API_KEY -- node tools/badges/generate.mjs [--only slug,slug] [--force]
 *
 * Every call's token usage and cost estimate is appended to spend.json.
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const web = join(here, "..", "..");
const prompts = JSON.parse(readFileSync(join(here, "prompts.json"), "utf8"));

const MODEL = prompts.model;
// Published rates for GPT-Image-2.6 (USD per million tokens): image output 30, text input 5.
const RATE = { output: 30 / 1e6, textInput: 5 / 1e6, imageInput: 8 / 1e6 };

/** The site's palette, read from :root in src/styles.css. */
export function palette() {
  const css = readFileSync(join(web, "src", "styles.css"), "utf8");
  const get = (name) => {
    const m = new RegExp(`${name}:\\s*(#[0-9a-fA-F]{6})`).exec(css);
    if (!m) throw new Error(`no ${name} in styles.css`);
    return m[1].toLowerCase();
  };
  return { bg: get("--p-bg"), surface: get("--p-surface"), accent: get("--p-accent"), yes: get("--yes"), no: get("--no"), muted: get("--p-muted") };
}

export function stylePrompt() {
  const p = palette();
  return prompts.style.replace(/\{(\w+)\}/g, (_, k) => {
    if (!(k in p)) throw new Error(`unknown colour {${k}}`);
    return p[k];
  });
}

async function generate(slug, motif) {
  const prompt = `${stylePrompt()}\n\nThe motif: ${motif}`;
  const res = await fetch("https://api.openai.com/v1/images/generations", {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${process.env.OPENAI_API_KEY}` },
    body: JSON.stringify({ model: MODEL, prompt, size: prompts.size, quality: prompts.quality, background: "transparent", output_format: "png", n: 1 }),
  });
  const body = await res.json();
  if (!res.ok) throw new Error(`${slug}: ${res.status} ${body?.error?.message ?? "error"}`);
  const usage = body.usage ?? {};
  const textIn = usage.input_tokens_details?.text_tokens ?? usage.input_tokens ?? 0;
  const imageIn = usage.input_tokens_details?.image_tokens ?? 0;
  const out = usage.output_tokens ?? 0;
  const cost = out * RATE.output + textIn * RATE.textInput + imageIn * RATE.imageInput;
  return { png: Buffer.from(body.data[0].b64_json, "base64"), usage, cost };
}

async function main() {
  if (!process.env.OPENAI_API_KEY) throw new Error("OPENAI_API_KEY is not set (run through `secret exec`)");
  const args = process.argv.slice(2);
  const force = args.includes("--force");
  const onlyAt = args.indexOf("--only");
  const only = onlyAt >= 0 ? new Set(args[onlyAt + 1].split(",")) : null;
  const base = join(here, "base");
  mkdirSync(base, { recursive: true });
  const spendFile = join(here, "spend.json");
  const spend = existsSync(spendFile) ? JSON.parse(readFileSync(spendFile, "utf8")) : { calls: [] };

  for (const [slug, motif] of Object.entries(prompts.badges)) {
    if (only && !only.has(slug)) continue;
    const file = join(base, `${slug}.png`);
    if (existsSync(file) && !force) {
      console.log(`${slug}: kept (pass --force to redo)`);
      continue;
    }
    const { png, usage, cost } = await generate(slug, motif);
    writeFileSync(file, png);
    spend.calls.push({ slug, model: MODEL, size: prompts.size, quality: prompts.quality, at: new Date().toISOString(), usage, usd: Number(cost.toFixed(4)) });
    spend.total_usd = Number(spend.calls.reduce((a, c) => a + c.usd, 0).toFixed(4));
    writeFileSync(spendFile, JSON.stringify(spend, null, 2) + "\n");
    console.log(`${slug}: ${png.length} bytes, ~$${cost.toFixed(3)} (total ~$${spend.total_usd})`);
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((e) => {
    console.error(e.message);
    process.exit(1);
  });
}
