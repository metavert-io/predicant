/**
 * Market tags: 1–3 short, case-insensitive words a market's creator attaches
 * once (`tag_market`). A port of programs/predicant/src/tags.rs, checked
 * against the program's own code through rust-vectors.json (tags.test.ts).
 *
 * A tag is ASCII. A–Z become a–z; what is left must be [a-z0-9-], 1–24 bytes,
 * with no hyphen at either end and no two hyphens in a row.
 */
import { Connection, PublicKey } from "@solana/web3.js";
import idlJson from "../idl/predicant.json";
import { PROGRAM_ID } from "./constants";

export const MAX_TAGS = 3;
export const MAX_TAG_LEN = 24;

/** Why tags were refused: the program's TagError, by its stable code. */
export type TagErrorCode = "count" | "length" | "character" | "hyphen" | "duplicate";

export type TagResult = { tag: string } | { error: TagErrorCode };
export type TagsResult = { tags: string[] } | { error: TagErrorCode };

/** The program's error messages, for people. */
export const TAG_ERROR_TEXT: Record<TagErrorCode, string> = {
  count: "A market takes 1 to 3 tags.",
  length: "A tag is 1 to 24 characters.",
  character: "A tag uses only letters, digits and hyphens.",
  hyphen: "A tag can't start or end with a hyphen or have two in a row.",
  duplicate: "That tag is already added (tags are case-insensitive).",
};

const HYPHEN = 0x2d;

/** Normalize one tag exactly as the program does: lowercase A–Z, then check. Nothing is trimmed. */
export function normalizeTag(raw: string): TagResult {
  const b = new TextEncoder().encode(raw);
  if (b.length === 0 || b.length > MAX_TAG_LEN) return { error: "length" };
  const out: number[] = [];
  for (const c0 of b) {
    const c = c0 >= 0x41 && c0 <= 0x5a ? c0 + 0x20 : c0;
    const ok = (c >= 0x61 && c <= 0x7a) || (c >= 0x30 && c <= 0x39) || c === HYPHEN;
    if (!ok) return { error: "character" };
    if (c === HYPHEN && out[out.length - 1] === HYPHEN) return { error: "hyphen" };
    out.push(c);
  }
  if (out[0] === HYPHEN || out[out.length - 1] === HYPHEN) return { error: "hyphen" };
  return { tag: String.fromCharCode(...out) };
}

/** A market's tags: 1–3, distinct after lowercasing, in the given order. */
export function normalizeTags(raw: string[]): TagsResult {
  if (raw.length === 0 || raw.length > MAX_TAGS) return { error: "count" };
  const out: string[] = [];
  for (const t of raw) {
    const n = normalizeTag(t);
    if ("error" in n) return n;
    if (out.includes(n.tag)) return { error: "duplicate" };
    out.push(n.tag);
  }
  return { tags: out };
}

// ------------------------------------------------------------------ the account

/** sha256("account:MarketTags")[..8], from the IDL. */
export const MARKET_TAGS_DISCRIMINATOR: number[] = (idlJson as { accounts: Array<{ name: string; discriminator: number[] }> }).accounts.find(
  (a) => a.name === "MarketTags",
)!.discriminator;

/** sha256("global:tag_market")[..8], from the IDL. */
export const TAG_MARKET_DISCRIMINATOR: number[] = (idlJson as { instructions: Array<{ name: string; discriminator: number[] }> }).instructions.find(
  (i) => i.name === "tag_market",
)!.discriminator;

/** MarketTags layout (116 bytes): discriminator, market at 8, slot i (length byte + 24 bytes) at 40 + 25·i, bump at 115. */
export const MARKET_TAGS_LEN = 116;
export const slotOffset = (i: number) => 40 + 25 * i;

/** memcmp bytes that match a normalized tag in any slot: [len, ...bytes]. */
export function memcmpBytes(tag: string): Uint8Array {
  const b = new TextEncoder().encode(tag);
  return Uint8Array.from([b.length, ...b]);
}

export function marketTagsPda(market: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([new TextEncoder().encode("tags"), market.toBytes()], PROGRAM_ID)[0];
}

/** A MarketTags account's market and tags, or null if the data isn't one. */
export function decodeMarketTags(data: Uint8Array): { market: string; tags: string[] } | null {
  if (data.length < MARKET_TAGS_LEN) return null;
  for (let i = 0; i < 8; i++) if (data[i] !== MARKET_TAGS_DISCRIMINATOR[i]) return null;
  const market = new PublicKey(data.subarray(8, 40)).toBase58();
  const tags: string[] = [];
  for (let i = 0; i < MAX_TAGS; i++) {
    const o = slotOffset(i);
    const len = Math.min(data[o], MAX_TAG_LEN);
    if (len > 0) tags.push(String.fromCharCode(...data.subarray(o + 1, o + 1 + len)));
  }
  return { market, tags };
}

// ------------------------------------------------------------------ does the deployed program take tags?

/** Whether program code holds the instruction with this Anchor discriminator (Anchor keeps each one in the binary). */
export function codeHasInstruction(code: Uint8Array, disc: number[]): boolean {
  const n = disc.length;
  outer: for (let i = 0; i + n <= code.length; i++) {
    for (let j = 0; j < n; j++) if (code[i + j] !== disc[j]) continue outer;
    return true;
  }
  return false;
}

const UPGRADEABLE_LOADER = "BPFLoaderUpgradeab1e11111111111111111111111";
const supportCache = new WeakMap<Connection, Promise<boolean>>();

/**
 * Whether the deployed program takes `tag_market` (programs deployed before
 * tags don't). Reads the program's code once per connection (~750 KB); an
 * RPC failure reads as "no", so the app never sends what might fail.
 */
export function tagsSupported(connection: Connection): Promise<boolean> {
  let p = supportCache.get(connection);
  if (!p) {
    p = (async () => {
      const program = await connection.getAccountInfo(PROGRAM_ID);
      if (!program) return false;
      let code: Uint8Array = program.data;
      if (program.owner.toBase58() === UPGRADEABLE_LOADER && program.data.length >= 36 && program.data[0] === 2) {
        const data = await connection.getAccountInfo(new PublicKey(program.data.subarray(4, 36)));
        if (!data) return false;
        code = data.data;
      }
      return codeHasInstruction(code, TAG_MARKET_DISCRIMINATOR);
    })().catch(() => {
      supportCache.delete(connection);
      return false;
    });
    supportCache.set(connection, p);
  }
  return p;
}
