/**
 * Badges: non-transferable Token-2022 NFTs minted by the predicant-badges
 * program (programs/predicant-badges). The gateway counts progress and builds
 * claim transactions (GET /v1/badges/{owner}, POST /v1/tx/claim-badge); this
 * file reads them, checks every claim transaction before the wallet signs it
 * (checkClaimTx, the same rules as predicant_badges::txcheck). The app never
 * burns a badge: holders do that in their own wallet. Without a gateway, owned and burned badges are
 * still read straight from the chain.
 */
import { Connection, PublicKey, Transaction, VersionedTransaction } from "@solana/web3.js";
import { Buffer } from "buffer";
import { ATA_PROGRAM, TOKEN_2022_PROGRAM } from "./constants";

export const BADGES_PROGRAM = new PublicKey("Cq5reR36nhGtJf1NX2DiUQhszozDLDNsmeoMerP9mdAq");
export const COMPUTE_BUDGET_PROGRAM = new PublicKey("ComputeBudget111111111111111111111111111111");
export const ED25519_PROGRAM = new PublicKey("Ed25519SigVerify111111111111111111111111111");

/** The most a claim may ask for (same caps as txcheck.rs). */
export const MAX_CU_LIMIT = 1_400_000;
export const MAX_CU_PRICE = 100_000n;

/** Instruction discriminators from target/idl/predicant_badges.json. */
export const CLAIM_ONCHAIN = [158, 226, 79, 34, 225, 10, 7, 224];
export const CLAIM_ATTESTED = [226, 214, 56, 100, 135, 135, 237, 0];

export type Tier = "bronze" | "silver" | "gold";
export const TIERS: Record<Tier, number> = { bronze: 1, silver: 2, gold: 3 };
export const tierNumber = (t: Tier | null | undefined): number => (t ? TIERS[t] : 0);

export interface CatalogEntry {
  id: number;
  slug: string;
  name: string;
  proof: "on-chain" | "attested";
  tiered: boolean;
  description: string;
}

/** Same ids and slugs as programs/predicant-badges/src/catalog.rs. */
export const CATALOG: CatalogEntry[] = [
  { id: 1, slug: "called-it", name: "Called It", proof: "on-chain", tiered: false, description: "Hold winning shares of a market that settled YES or NO. Claim it before you cash them in." },
  { id: 2, slug: "market-maker", name: "Market Maker", proof: "on-chain", tiered: false, description: "Create a market that settled YES or NO." },
  { id: 3, slug: "witness", name: "Witness", proof: "on-chain", tiered: false, description: "Run a registered witness that hasn't been slashed." },
  { id: 4, slug: "first-prediction", name: "First Prediction", proof: "attested", tiered: false, description: "Have your first order filled." },
  { id: 5, slug: "regular", name: "Regular", proof: "attested", tiered: true, description: "Have 10, 50 or 250 orders filled." },
  { id: 6, slug: "high-roller", name: "High Roller", proof: "attested", tiered: true, description: "Trade $100, $1,000 or $10,000 in filled orders." },
  { id: 7, slug: "long-shot", name: "Long Shot", proof: "attested", tiered: false, description: "Buy a side for under 20¢ that goes on to win." },
  { id: 8, slug: "sure-thing", name: "Sure Thing", proof: "attested", tiered: false, description: "Win five markets where you bought above 80¢." },
  { id: 9, slug: "hat-trick", name: "Hat Trick", proof: "attested", tiered: false, description: "Win three markets in a row." },
  { id: 10, slug: "polymath", name: "Polymath", proof: "attested", tiered: false, description: "Trade on sports, weather and crypto markets." },
  { id: 11, slug: "early-bird", name: "Early Bird", proof: "attested", tiered: false, description: "Be in the first batch to fill in a new market." },
  { id: 12, slug: "contrarian", name: "Contrarian", proof: "attested", tiered: false, description: "Bet against a 75% favourite and win." },
  { id: 13, slug: "keeper", name: "Keeper", proof: "attested", tiered: false, description: "Clear a batch of orders." },
  { id: 14, slug: "settler", name: "Settler", proof: "attested", tiered: false, description: "Post the reading or evidence that decided a market." },
];

const TIER_TARGETS: Record<string, [number, number, number]> = { regular: [10, 50, 250], "high-roller": [100, 1_000, 10_000] };

export type BadgeState = "owned" | "burned" | "claimable" | "locked";

/** One badge (one tier of a tiered badge) as GET /v1/badges/{owner} returns it. */
export interface BadgeItem {
  id: number;
  slug: string;
  name: string;
  tier: Tier | null;
  proof: "on-chain" | "attested";
  description: string;
  image: string;
  metadata: string;
  progress: { current: number; target: number; unit: string; text: string };
  eligible: boolean;
  state: BadgeState;
  mint: string;
  token_account: string;
  receipt: string;
  evidence: string[];
}

export interface BadgesView {
  owner: string;
  program_id: string;
  attester: string | null;
  attested_available: boolean;
  claimable: number;
  owned: number;
  badges: BadgeItem[];
  /** Set when this view was read from the chain alone (no progress counts). */
  chainOnly?: boolean;
}

export interface ClaimBuilt {
  transaction: string;
  message: string;
  owner: string;
  badge: string;
  badge_id: number;
  tier: Tier | null;
  mint: string;
}

const enc = (s: string) => new TextEncoder().encode(s);

export function badgeMint(badge: number, tier: number, owner: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([enc("mint"), Uint8Array.of(badge), Uint8Array.of(tier), owner.toBytes()], BADGES_PROGRAM)[0];
}

export function badgeReceipt(badge: number, tier: number, owner: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([enc("receipt"), Uint8Array.of(badge), Uint8Array.of(tier), owner.toBytes()], BADGES_PROGRAM)[0];
}

/** The wallet's Token-2022 account for its badge mint. */
export function badgeTokenAccount(badge: number, tier: number, owner: PublicKey): PublicKey {
  const mint = badgeMint(badge, tier, owner);
  return PublicKey.findProgramAddressSync([owner.toBytes(), TOKEN_2022_PROGRAM.toBytes(), mint.toBytes()], ATA_PROGRAM)[0];
}

/** What one badge asks for: a tier names its own threshold ("Have 50 orders filled."). */
export function askText(b: { slug: string; tier: Tier | null; description: string }): string {
  if (!b.tier || !TIER_TARGETS[b.slug]) return b.description;
  const n = TIER_TARGETS[b.slug][tierNumber(b.tier) - 1];
  return b.slug === "regular" ? `Have ${n} orders filled.` : `Trade $${n.toLocaleString("en-US")} in filled orders.`;
}

/** How far along a locked badge is, 0–1 (0 without counted progress). */
export function progressShare(b: Pick<BadgeItem, "state" | "progress">): number {
  if (b.state !== "locked" || !(b.progress.target > 0)) return 0;
  return Math.max(0, Math.min(1, b.progress.current / b.progress.target));
}

/** The locked badge closest to unlocking (some progress made), or null. Ties go to the one with less left to do. */
export function closestBadge(view: Pick<BadgesView, "badges" | "chainOnly"> | null): { badge: BadgeItem; share: number } | null {
  if (!view || view.chainOnly) return null;
  let best: { badge: BadgeItem; share: number } | null = null;
  for (const b of view.badges) {
    const share = progressShare(b);
    if (share <= 0 || share >= 1) continue;
    const left = b.progress.target - b.progress.current;
    if (!best || share > best.share || (share === best.share && left < best.badge.progress.target - best.badge.progress.current)) best = { badge: b, share };
  }
  return best;
}

const EARNED_ORDER: Record<BadgeState, number> = { claimable: 0, owned: 1, locked: 2, burned: 3 };

/**
 * The Rewards page's order: earned (ready to mint, then held), then the locked
 * ones closest to unlocking, then everything else (no progress yet, burned).
 * Ties keep catalog order.
 */
export function rewardsOrder(badges: readonly BadgeItem[]): BadgeItem[] {
  const group = (b: BadgeItem) => (b.state === "claimable" || b.state === "owned" ? EARNED_ORDER[b.state] : b.state === "locked" && progressShare(b) > 0 ? 2 : b.state === "locked" ? 3 : 4);
  return badges
    .map((b, i) => ({ b, i }))
    .sort((x, y) => group(x.b) - group(y.b) || progressShare(y.b) - progressShare(x.b) || x.i - y.i)
    .map((x) => x.b);
}

export function stem(slug: string, tier: Tier | null): string {
  return tier ? `${slug}-${tier}` : slug;
}

export function displayName(b: { name: string; tier: Tier | null }): string {
  return b.tier ? `${b.name} (${b.tier[0].toUpperCase()}${b.tier.slice(1)})` : b.name;
}

/** Every (badge, tier) pair, in catalog order. */
export function allSlots(): Array<{ entry: CatalogEntry; tier: Tier | null }> {
  return CATALOG.flatMap((entry): Array<{ entry: CatalogEntry; tier: Tier | null }> => (entry.tiered ? (["bronze", "silver", "gold"] as Tier[]).map((tier) => ({ entry, tier })) : [{ entry, tier: null }]));
}

// ---------------------------------------------------------------------------
// Reading

async function gatewayJson<T>(url: string, init?: RequestInit): Promise<T> {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 30_000);
  try {
    const res = await fetch(url, { ...init, signal: ctrl.signal, headers: { "content-type": "application/json", ...(init?.headers ?? {}) } });
    const body = (await res.json().catch(() => null)) as (T & { error?: string }) | null;
    if (!res.ok || body === null) throw new Error(body?.error ?? `The gateway answered ${res.status}.`);
    return body;
  } finally {
    clearTimeout(timer);
  }
}

export function fetchBadges(gateway: string, owner: string): Promise<BadgesView> {
  return gatewayJson<BadgesView>(`${gateway}/v1/badges/${owner}`);
}

export function buildClaim(gateway: string, owner: string, slug: string, tier: Tier | null): Promise<ClaimBuilt> {
  return gatewayJson<ClaimBuilt>(`${gateway}/v1/tx/claim-badge`, { method: "POST", body: JSON.stringify({ owner, badge: slug, tier: tier ?? undefined }) });
}

/** Owned and burned badges read straight from Solana: no gateway needed, but no progress either. */
export async function readBadgesFromChain(connection: Connection, owner: string): Promise<BadgesView> {
  const o = new PublicKey(owner);
  const slots = allSlots();
  const receipts = slots.map((s) => badgeReceipt(s.entry.id, tierNumber(s.tier), o));
  const tokens = slots.map((s) => badgeTokenAccount(s.entry.id, tierNumber(s.tier), o));
  const infos = await connection.getMultipleAccountsInfo([...receipts, ...tokens], "confirmed");
  const badges = slots.map((s, i): BadgeItem => {
    const receipt = infos[i];
    const token = infos[slots.length + i];
    const state: BadgeState = token ? "owned" : receipt ? "burned" : "locked";
    return itemFor(s.entry, s.tier, o, state);
  });
  return {
    owner,
    program_id: BADGES_PROGRAM.toBase58(),
    attester: null,
    attested_available: false,
    claimable: 0,
    owned: badges.filter((b) => b.state === "owned").length,
    badges,
    chainOnly: true,
  };
}

function itemFor(entry: CatalogEntry, tier: Tier | null, owner: PublicKey, state: BadgeState, current = 0): BadgeItem {
  const t = tierNumber(tier);
  const target = tier ? TIER_TARGETS[entry.slug][t - 1] : 1;
  const unit = entry.slug === "high-roller" ? "dollars" : entry.slug === "regular" ? "orders" : "";
  const s = stem(entry.slug, tier);
  return {
    id: entry.id,
    slug: entry.slug,
    name: entry.name,
    tier,
    proof: entry.proof,
    description: entry.description,
    image: `/badges/${s}.png`,
    metadata: `/badges/${s}.json`,
    progress: { current, target, unit, text: unit === "dollars" ? `$${current.toLocaleString("en-US")} / $${target.toLocaleString("en-US")}` : unit ? `${current} / ${target} ${unit}` : "" },
    eligible: state !== "locked",
    state,
    mint: badgeMint(entry.id, t, owner).toBase58(),
    token_account: badgeTokenAccount(entry.id, t, owner).toBase58(),
    receipt: badgeReceipt(entry.id, t, owner).toBase58(),
    evidence: [],
  };
}

/** Demo-mode badges (no network): a few earned, one held, the rest in progress. */
export function demoBadges(owner: string, held: Set<string>, burned: Set<string>): BadgesView {
  const o = new PublicKey(owner);
  const progress: Record<string, number> = { "first-prediction": 1, regular: 7, "high-roller": 340, "called-it": 1, polymath: 2, "hat-trick": 1, "long-shot": 1 };
  const badges = allSlots().map(({ entry, tier }) => {
    const key = stem(entry.slug, tier);
    const current = progress[entry.slug] ?? 0;
    const target = tier ? TIER_TARGETS[entry.slug][tierNumber(tier) - 1] : entry.slug === "polymath" ? 3 : entry.slug === "hat-trick" ? 3 : 1;
    const earned = current >= target;
    const state: BadgeState = held.has(key) ? "owned" : burned.has(key) ? "burned" : earned ? "claimable" : "locked";
    const item = itemFor(entry, tier, o, state, current);
    if (!tier) {
      const unit = entry.slug === "polymath" ? "kinds" : entry.slug === "hat-trick" ? "wins in a row" : "";
      item.progress = { current: Math.min(current, target), target, unit, text: unit ? `${Math.min(current, target)} / ${target} ${unit}` : "" };
    }
    item.eligible = earned || state === "owned" || state === "burned";
    return item;
  });
  return {
    owner,
    program_id: BADGES_PROGRAM.toBase58(),
    attester: null,
    attested_available: true,
    claimable: badges.filter((b) => b.state === "claimable").length,
    owned: badges.filter((b) => b.state === "owned").length,
    badges,
  };
}

// ---------------------------------------------------------------------------
// Checking a gateway-built claim before signing

/**
 * Decode a gateway-built claim and refuse it unless it holds only compute
 * budget (capped), the voucher's ed25519 check (attested claims only), the
 * wallet's own badge account, and exactly one claim for the badge and tier the
 * person clicked, by and paid for by their wallet alone. Returns the decoded
 * transaction (sign that object, never the raw bytes again).
 */
export function checkClaimTx(base64: string, owner: string, badge: number, tier: number): Transaction {
  const bytes = Buffer.from(base64, "base64");
  let version: "legacy" | number;
  try {
    version = VersionedTransaction.deserialize(bytes).version;
  } catch {
    throw new Error("The gateway's transaction couldn't be read.");
  }
  if (version !== "legacy") throw new Error("The gateway sent an unexpected kind of transaction.");
  const tx = Transaction.from(bytes);
  const o = new PublicKey(owner);
  const mint = badgeMint(badge, tier, o);

  if (!tx.feePayer?.equals(o)) throw new Error("The fee payer isn't your wallet.");
  if (tx.signatures.length !== 1 || !tx.signatures[0].publicKey.equals(o)) throw new Error("The transaction asks for more signers than your wallet.");

  let claims = 0;
  let ed = 0;
  let attested = false;
  for (const ix of tx.instructions) {
    const acct = (i: number) => ix.keys[i]?.pubkey;
    for (const k of ix.keys) {
      if (k.isSigner && !k.pubkey.equals(o)) throw new Error("The transaction asks for another signer.");
    }
    const data = ix.data;
    if (ix.programId.equals(COMPUTE_BUDGET_PROGRAM)) {
      if (data[0] === 2 && data.length === 5) {
        if (data.readUInt32LE(1) > MAX_CU_LIMIT) throw new Error("The compute limit is too high.");
      } else if (data[0] === 3 && data.length === 9) {
        if (data.readBigUInt64LE(1) > MAX_CU_PRICE) throw new Error("The priority fee is too high.");
      } else {
        throw new Error("The transaction has an unexpected compute-budget instruction.");
      }
    } else if (ix.programId.equals(ED25519_PROGRAM)) {
      ed += 1;
    } else if (ix.programId.equals(ATA_PROGRAM)) {
      const ok = (data.length === 0 || data[0] === 0 || data[0] === 1) && acct(0)?.equals(o) && acct(2)?.equals(o) && acct(3)?.equals(mint);
      if (!ok) throw new Error("The transaction has an unexpected token-account instruction.");
    } else if (ix.programId.equals(BADGES_PROGRAM)) {
      claims += 1;
      const disc = Array.from(data.subarray(0, 8));
      if (disc.length < 8) throw new Error("The claim is malformed.");
      if (same(disc, CLAIM_ATTESTED)) attested = true;
      else if (!same(disc, CLAIM_ONCHAIN)) throw new Error("The badge instruction isn't a claim.");
      if (data[8] !== badge || data[9] !== tier) throw new Error("The claim is for a different badge.");
      if (!acct(0)?.equals(o)) throw new Error("The claim is for a different wallet.");
      if (!acct(2)?.equals(mint)) throw new Error("The claim mints a different badge account.");
    } else {
      throw new Error(`The transaction calls an unexpected program (${ix.programId.toBase58()}).`);
    }
  }
  if (claims !== 1) throw new Error("The transaction must hold exactly one claim.");
  if (ed > (attested ? 1 : 0)) throw new Error("The transaction has an unexpected signature check.");
  if (attested && ed !== 1) throw new Error("The voucher's signature check is missing.");
  return tx;
}

const same = (a: number[], b: number[]) => a.length === b.length && a.every((x, i) => x === b[i]);
