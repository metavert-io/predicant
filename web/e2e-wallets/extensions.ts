/**
 * The real wallet extensions, from the Chrome Web Store, pinned by version and sha256 in
 * extensions.json. The store serves only its latest build, so a pinned build is kept in a
 * cache outside the repo (~/.cache/predicant-e2e-wallets, or PREDICANT_WALLET_CACHE) and is
 * re-downloaded only while the store still serves that exact version.
 *
 * Downloads are untrusted data: each goes into its own new folder, its sha256 must match both
 * the store's update answer and the pin, and nothing in it is run except by Chromium loading
 * the unpacked extension. They are never committed.
 *
 *   npx tsx e2e-wallets/extensions.ts check          pinned vs the store's current versions
 *   npx tsx e2e-wallets/extensions.ts fetch [name]   make sure the pinned builds are cached
 *   npx tsx e2e-wallets/extensions.ts pin <name>     pin (and cache) the store's current build
 */
import { createHash, randomBytes } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export type WalletName = "phantom" | "solflare" | "backpack";

interface Pin {
  id: string;
  version: string;
  sha256: string;
  pinned: string;
}

const HERE = dirname(fileURLToPath(import.meta.url));
const LOCK = join(HERE, "extensions.json");
/** The Chrome version the update check claims to be (the store picks a build that runs on it). */
const PRODVERSION = "144.0.7500.0";

export function cacheRoot(): string {
  return process.env.PREDICANT_WALLET_CACHE ?? join(homedir(), ".cache", "predicant-e2e-wallets");
}

export function pins(): Record<WalletName, Pin> {
  return JSON.parse(readFileSync(LOCK, "utf8"));
}

/** What the store serves today: version, sha256 and where to download it. */
export async function storeLatest(id: string): Promise<{ version: string; sha256: string; url: string; size: number }> {
  const q = new URLSearchParams({ response: "updatecheck", prodversion: PRODVERSION, acceptformat: "crx3", x: `id=${id}&uc` });
  const res = await fetch(`https://clients2.google.com/service/update2/crx?${q}`);
  if (!res.ok) throw new Error(`Chrome Web Store update check for ${id}: HTTP ${res.status}`);
  const xml = (await res.text()).match(/<updatecheck\b[^>]*>/)?.[0] ?? "";
  const attr = (k: string) => xml.match(new RegExp(`\\b${k}="([^"]*)"`))?.[1];
  const version = attr("version");
  const sha256 = attr("hash_sha256");
  const url = attr("codebase");
  if (!version || !sha256 || !url || attr("status") !== "ok") throw new Error(`Chrome Web Store has no build for ${id}`);
  return { version, sha256, url, size: Number(attr("size") ?? 0) };
}

/** The unpacked folder for a pinned build (it may not exist yet). */
export function unpackedDir(name: WalletName, version: string): string {
  return join(cacheRoot(), "extensions", `${name}-${version}`, "unpacked");
}

/** Chrome's extension id for a public key: the first 16 bytes of its sha256, as letters a–p. */
export function extensionId(publicKey: Buffer): string {
  const h = createHash("sha256").update(publicKey).digest().subarray(0, 16);
  return [...h].map((b) => String.fromCharCode(97 + (b >> 4)) + String.fromCharCode(97 + (b & 15))).join("");
}

/** Read protobuf length-delimited fields (wire type 2) of one message; other wire types are skipped. */
function protoFields(buf: Buffer): Array<{ field: number; value: Buffer }> {
  const out: Array<{ field: number; value: Buffer }> = [];
  let i = 0;
  const varint = () => {
    let r = 0n;
    let s = 0n;
    for (;;) {
      const b = buf[i++];
      if (b === undefined) throw new Error("truncated protobuf");
      r |= BigInt(b & 0x7f) << s;
      if (!(b & 0x80)) return r;
      s += 7n;
    }
  };
  while (i < buf.length) {
    const tag = Number(varint());
    const wire = tag & 7;
    if (wire === 2) {
      const len = Number(varint());
      out.push({ field: tag >> 3, value: buf.subarray(i, i + len) });
      i += len;
    } else if (wire === 0) varint();
    else if (wire === 1) i += 8;
    else if (wire === 5) i += 4;
    else throw new Error(`unexpected protobuf wire type ${wire}`);
  }
  return out;
}

/**
 * Split a CRX3 file into its zip and the public key whose id is `id` (so the unpacked copy keeps
 * the store's extension id: some wallets check it).
 */
export function splitCrx(crx: Buffer, id: string): { zip: Buffer; publicKey: Buffer } {
  if (crx.subarray(0, 4).toString("latin1") !== "Cr24" || crx.readUInt32LE(4) !== 3) throw new Error("not a CRX3 file");
  const headerLen = crx.readUInt32LE(8);
  const header = crx.subarray(12, 12 + headerLen);
  const zip = crx.subarray(12 + headerLen);
  // CrxFileHeader: 2 = sha256_with_rsa, 3 = sha256_with_ecdsa (AsymmetricKeyProof { 1: public_key, 2: signature }).
  for (const f of protoFields(header)) {
    if (f.field !== 2 && f.field !== 3) continue;
    const key = protoFields(f.value).find((p) => p.field === 1)?.value;
    if (key && extensionId(key) === id) return { zip, publicKey: Buffer.from(key) };
  }
  throw new Error(`no key in the CRX matches extension id ${id}`);
}

async function download(name: WalletName, id: string, expectSha: string, url: string, version: string): Promise<string> {
  const finalDir = join(cacheRoot(), "extensions", `${name}-${version}`);
  // A fresh, empty folder for this download; it becomes the cache entry only once verified.
  const work = join(cacheRoot(), "extensions", `.${name}-${version}.${randomBytes(4).toString("hex")}`);
  mkdirSync(work, { recursive: true });
  try {
    const res = await fetch(url);
    if (!res.ok) throw new Error(`download ${name} ${version}: HTTP ${res.status}`);
    const crx = Buffer.from(await res.arrayBuffer());
    const sha = createHash("sha256").update(crx).digest("hex");
    if (sha !== expectSha) throw new Error(`${name} ${version}: sha256 ${sha} does not match ${expectSha}`);
    writeFileSync(join(work, `${name}-${version}.crx`), crx);
    const { zip, publicKey } = splitCrx(crx, id);
    writeFileSync(join(work, "ext.zip"), zip);
    // unzip refuses paths that climb out of the target folder.
    execFileSync("unzip", ["-q", "-o", join(work, "ext.zip"), "-d", join(work, "unpacked")], { stdio: ["ignore", "ignore", "pipe"] });
    rmSync(join(work, "ext.zip"));
    const mf = join(work, "unpacked", "manifest.json");
    const manifest = JSON.parse(readFileSync(mf, "utf8"));
    if (manifest.version !== version) throw new Error(`${name}: manifest says ${manifest.version}, the store said ${version}`);
    manifest.key = publicKey.toString("base64");
    writeFileSync(mf, JSON.stringify(manifest));
    rmSync(finalDir, { recursive: true, force: true });
    renameSync(work, finalDir);
    return join(finalDir, "unpacked");
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

/** The pinned build of `name`, unpacked and ready for --load-extension. Downloads it if the store still serves it. */
export async function ensureExtension(name: WalletName): Promise<{ dir: string; id: string; version: string }> {
  const pin = pins()[name];
  if (!pin) throw new Error(`no pin for ${name} in extensions.json`);
  const dir = unpackedDir(name, pin.version);
  const crx = join(dirname(dir), `${name}-${pin.version}.crx`);
  if (existsSync(join(dir, "manifest.json")) && existsSync(crx)) {
    const sha = createHash("sha256").update(readFileSync(crx)).digest("hex");
    if (sha === pin.sha256) return { dir, id: pin.id, version: pin.version };
  }
  const latest = await storeLatest(pin.id);
  if (latest.version !== pin.version || latest.sha256 !== pin.sha256) {
    throw new Error(
      `${name} ${pin.version} is pinned but not cached, and the Chrome Web Store now serves ${latest.version}. ` +
        `Run \`npx tsx e2e-wallets/extensions.ts pin ${name}\` to test against ${latest.version}.`,
    );
  }
  return { dir: await download(name, pin.id, pin.sha256, latest.url, pin.version), id: pin.id, version: pin.version };
}

async function main(argv: string[]): Promise<void> {
  const [cmd = "check", only] = argv;
  const all = pins();
  const names = (only ? [only] : Object.keys(all)) as WalletName[];
  if (cmd === "check") {
    for (const n of names) {
      const l = await storeLatest(all[n].id);
      const state = l.version === all[n].version ? "current" : `store now serves ${l.version}`;
      const cached = existsSync(join(unpackedDir(n, all[n].version), "manifest.json")) ? "cached" : "not cached";
      console.log(`${n.padEnd(9)} pinned ${all[n].version} (${cached}), ${state}`);
    }
  } else if (cmd === "fetch") {
    for (const n of names) console.log(`${n}: ${(await ensureExtension(n)).dir}`);
  } else if (cmd === "pin") {
    if (!only) throw new Error("pin needs a wallet name");
    const n = only as WalletName;
    const l = await storeLatest(all[n].id);
    const dir = await download(n, all[n].id, l.sha256, l.url, l.version);
    all[n] = { id: all[n].id, version: l.version, sha256: l.sha256, pinned: new Date().toISOString().slice(0, 10) };
    writeFileSync(LOCK, JSON.stringify(all, null, 2) + "\n");
    console.log(`${n}: pinned ${l.version} (${dir})`);
  } else throw new Error(`unknown command ${cmd}`);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main(process.argv.slice(2)).catch((e) => {
    console.error(e instanceof Error ? e.message : e);
    process.exit(1);
  });
}
