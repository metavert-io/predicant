/**
 * Checks a transaction the gateway built against the action the person asked
 * for, before the wallet is asked to sign it. A gateway is optional and anyone
 * can run one, so the app never signs what a gateway returns without reading
 * it first: who pays, which programs run, which Predicant instruction, on which
 * market, for whom, and the amounts.
 */
import { BorshInstructionCoder, Idl } from "@anchor-lang/core";
import type BN from "bn.js";
import { ComputeBudgetProgram, PublicKey, Transaction, TransactionInstruction } from "@solana/web3.js";
import idlJson from "../idl/predicant.json";
import type { Action } from "./actions";
import { ATA_PROGRAM, PROGRAM_ID } from "./constants";
import { bytesToHex, eventId } from "./eventspec";
import { marketPda } from "./pda";
import { marketTagsPda, normalizeTags } from "./tags";

export class UnexpectedTransaction extends Error {
  constructor(reason: string) {
    super(`The gateway returned a transaction that doesn't match what you asked for (${reason}). Nothing was signed.`);
    this.name = "UnexpectedTransaction";
  }
}

const idl = { ...(idlJson as object), address: PROGRAM_ID.toBase58() } as unknown as Idl;
const coder = new BorshInstructionCoder(idl);
const accountNames = new Map<string, string[]>(
  (idl.instructions as { name: string; accounts: { name: string }[] }[]).map((i) => [i.name, i.accounts.map((a) => a.name)]),
);

/** The most a gateway-built transaction may ask for in compute. */
export const MAX_COMPUTE_UNITS = 1_400_000;
/** Priority fee ceiling (micro-lamports per unit): 0.01 SOL at the unit cap. */
export const MAX_MICRO_LAMPORTS = 7_000;
/** Associated-account creations a single transaction may carry. */
export const MAX_ATA_CREATES = 3;

/** Which Predicant instructions each action may contain, and how many in all. */
const ALLOWED: Record<Action["type"], { names: string[]; max: number }> = {
  order: { names: ["place_order"], max: 1 },
  claim: { names: ["claim_order"], max: 1 },
  sets: { names: ["sets"], max: 1 },
  observe: { names: ["observe_pyth", "observe_account", "observe_web"], max: 3 },
  settle: { names: ["settle"], max: 1 },
  redeem: { names: ["redeem"], max: 1 },
  /** Its max is the number of markets asked for (checkBuilt). */
  redeem_many: { names: ["redeem"], max: 0 },
  /** Each at most once; set_trading_end and tag_market only when asked for (checkPredicant). */
  create: { names: ["create_market", "set_trading_end", "tag_market", "open_market"], max: 4 },
  check_volume: { names: ["check_volume"], max: 2 },
  open_price: { names: ["record_open_price"], max: 2 },
  open: { names: ["open_market"], max: 1 },
};

/** The wallet that signs (and pays for) an action. */
export function signerOf(a: Action): string {
  switch (a.type) {
    case "order":
    case "sets":
    case "redeem":
    case "redeem_many":
      return a.owner;
    case "claim":
      return a.payer;
    case "observe":
      return a.observer;
    case "settle":
      return a.settler;
    case "create":
    case "open":
      return a.creator;
    case "check_volume":
    case "open_price":
      return a.submitter;
  }
}

function marketOf(a: Action): string | null {
  // A new market's address follows from its rule, close time and creator.
  if (a.type === "create") return marketPda(eventId(a.spec), new PublicKey(a.creator)).toBase58();
  return a.type === "redeem_many" ? null : a.market.address;
}

interface Decoded {
  name: string;
  data: Record<string, unknown>;
  accounts: Map<string, string>;
}

function decodePredicant(ix: TransactionInstruction): Decoded {
  const d = coder.decode(Buffer.from(ix.data));
  if (!d) throw new UnexpectedTransaction("an instruction Predicant doesn't have");
  const names = accountNames.get(d.name) ?? [];
  const accounts = new Map<string, string>();
  names.forEach((n, i) => {
    const k = ix.keys[i];
    if (k) accounts.set(n, k.pubkey.toBase58());
  });
  return { name: d.name, data: d.data as Record<string, unknown>, accounts };
}

const big = (v: unknown) => BigInt((v as BN).toString());

function checkComputeBudget(ix: TransactionInstruction) {
  const tag = ix.data[0];
  if (tag === 2) {
    if (ix.data.readUInt32LE(1) > MAX_COMPUTE_UNITS) throw new UnexpectedTransaction("a compute limit above the maximum");
  } else if (tag === 3) {
    if (ix.data.readBigUInt64LE(1) > BigInt(MAX_MICRO_LAMPORTS)) throw new UnexpectedTransaction("a priority fee above the maximum");
  } else if (tag === 4) {
    // A loaded-account-data limit only caps the transaction (send.ts sets one from simulation).
    if (ix.data.length !== 5) throw new UnexpectedTransaction("a malformed compute-budget instruction");
  } else {
    throw new UnexpectedTransaction("an unexpected compute-budget instruction");
  }
}

function checkAta(ix: TransactionInstruction, signer: string) {
  // Create (no data or 0) and CreateIdempotent (1) only; accounts: payer, ata, owner, mint, system, token.
  const tag = ix.data.length ? ix.data[0] : 0;
  if (tag !== 0 && tag !== 1) throw new UnexpectedTransaction("an unexpected token-account instruction");
  if (ix.keys[0]?.pubkey.toBase58() !== signer) throw new UnexpectedTransaction("a token account paid for by someone else");
}

function checkPredicant(a: Action, d: Decoded, signer: string) {
  const market = marketOf(a);
  if (market && d.accounts.get("market") !== market) throw new UnexpectedTransaction("a different market");
  switch (d.name) {
    case "place_order": {
      if (a.type !== "order") break;
      if (d.accounts.get("owner") !== a.owner) throw new UnexpectedTransaction("an order for someone else");
      if (Number(d.data.side) !== (a.side === "yes" ? 1 : 2)) throw new UnexpectedTransaction("the other side");
      if (Boolean(d.data.is_buy) !== (a.action === "buy")) throw new UnexpectedTransaction(a.action === "buy" ? "a sell" : "a buy");
      if (big(d.data.shares) !== a.shares) throw new UnexpectedTransaction("a different number of shares");
      if (big(d.data.limit) !== a.limit) throw new UnexpectedTransaction("a different price limit");
      return;
    }
    case "sets": {
      if (a.type !== "sets") break;
      if (d.accounts.get("owner") !== a.owner) throw new UnexpectedTransaction("sets for someone else");
      if (big(d.data.amount) !== a.amount || Boolean(d.data.mint) !== a.mint) throw new UnexpectedTransaction("a different amount");
      return;
    }
    case "redeem": {
      if (a.type !== "redeem" && a.type !== "redeem_many") break;
      if (d.accounts.get("owner") !== a.owner) throw new UnexpectedTransaction("a redemption for someone else");
      const it = a.type === "redeem" ? a : a.items.find((x) => x.market.address === d.accounts.get("market"));
      if (!it) throw new UnexpectedTransaction("a different market");
      if (big(d.data.yes) > it.yes || big(d.data.no) > it.no) throw new UnexpectedTransaction("more tokens than you hold");
      return;
    }
    case "claim_order": {
      if (a.type !== "claim") break;
      if (d.accounts.get("payer") !== signer) throw new UnexpectedTransaction("a different payer");
      if (d.accounts.get("owner") !== a.owner) throw new UnexpectedTransaction("an order belonging to someone else");
      return;
    }
    case "create_market": {
      if (a.type !== "create") break;
      if (d.accounts.get("creator") !== a.creator) throw new UnexpectedTransaction("a market created by someone else");
      if (d.accounts.get("collateral_mint") !== a.collateralMint) throw new UnexpectedTransaction("a different collateral token");
      // The program checks event_id against the spec it stores, so matching the
      // id computed here pins the rule and the close time.
      const id = bytesToHex(Uint8Array.from(d.data.event_id as number[]));
      if (id !== bytesToHex(eventId(a.spec))) throw new UnexpectedTransaction("a different rule or close time");
      const p = d.data.params as Record<string, unknown>;
      const q = a.params;
      const same =
        big(p.b) === q.b &&
        Number(p.initial_price_bps) === q.initialPriceBps &&
        Number(p.fee_bps) === q.feeBps &&
        Number(p.batch_slots) === q.batchSlots &&
        Number(p.challenge_slots) === q.challengeSlots &&
        big(p.keeper_bounty) === q.keeperBounty &&
        big(p.max_vault) === q.maxVault &&
        big(p.witness_fee) === (a.spec.rule.kind === "web_proof" ? q.witnessFee : 0n) &&
        big(p.clear_reward) === q.clearReward &&
        big(p.clear_reserve) === q.clearReserve &&
        big(p.order_fee) === q.orderFee;
      if (!same) throw new UnexpectedTransaction("different market settings");
      return;
    }
    case "set_trading_end": {
      if (a.type !== "create" || !a.tradingEndTs) break;
      if (d.accounts.get("creator") !== a.creator) throw new UnexpectedTransaction("a market created by someone else");
      if (Number(big(d.data.trading_end_ts)) !== a.tradingEndTs) throw new UnexpectedTransaction("a different end of trading");
      return;
    }
    case "tag_market": {
      if (a.type !== "create" || !a.tags?.length) break;
      if (d.accounts.get("payer") !== signer) throw new UnexpectedTransaction("tags paid for by someone else");
      if (d.accounts.get("creator") !== a.creator) throw new UnexpectedTransaction("tags signed by someone else");
      if (d.accounts.get("tags") !== marketTagsPda(new PublicKey(marketOf(a)!)).toBase58()) throw new UnexpectedTransaction("tags stored somewhere else");
      // The gateway normalizes tags as the program does (tags.rs); anything else is a different request.
      const want = normalizeTags(a.tags);
      const got = d.data.tags as string[];
      if (!("tags" in want) || !Array.isArray(got) || got.length !== want.tags.length || got.some((t, i) => t !== want.tags[i])) throw new UnexpectedTransaction("different tags");
      return;
    }
    case "open_market": {
      if (a.type !== "create" && a.type !== "open") break;
      if (d.accounts.get("creator") !== signer) throw new UnexpectedTransaction("a market opened by someone else");
      return;
    }
    case "settle":
    case "observe_pyth":
    case "observe_account":
    case "observe_web":
    case "check_volume":
    case "record_open_price": {
      // The signer only pays fees and rent here; the market was checked above.
      const who = d.accounts.get("settler") ?? d.accounts.get("observer") ?? d.accounts.get("submitter");
      if (who !== signer) throw new UnexpectedTransaction("a different signer");
      return;
    }
  }
  throw new UnexpectedTransaction(`an unexpected ${d.name}`);
}

/** Throws UnexpectedTransaction unless every transaction does only what `a` asks for. */
export function checkBuilt(a: Action, txs: Transaction[]): void {
  const signer = signerOf(a);
  const allowed = ALLOWED[a.type];
  let count = 0;
  const seen = new Set<string>();
  for (const tx of txs) {
    if (tx.feePayer?.toBase58() !== signer) throw new UnexpectedTransaction("someone else as the fee payer");
    let atas = 0;
    for (const ix of tx.instructions) {
      const program = ix.programId;
      if (program.equals(ComputeBudgetProgram.programId)) {
        checkComputeBudget(ix);
      } else if (program.equals(ATA_PROGRAM)) {
        if (++atas > MAX_ATA_CREATES) throw new UnexpectedTransaction("too many new token accounts");
        checkAta(ix, signer);
      } else if (program.equals(PROGRAM_ID)) {
        const d = decodePredicant(ix);
        if (!allowed.names.includes(d.name)) throw new UnexpectedTransaction(`an unexpected ${d.name}`);
        if (a.type === "create" && seen.has(d.name)) throw new UnexpectedTransaction(`a second ${d.name}`);
        seen.add(d.name);
        if (++count > (a.type === "redeem_many" ? a.items.length : allowed.max)) throw new UnexpectedTransaction("more instructions than asked for");
        checkPredicant(a, d, signer);
      } else {
        throw new UnexpectedTransaction(`a call to another program (${shortKey(program)})`);
      }
    }
  }
  if (count === 0) throw new UnexpectedTransaction("no Predicant instruction");
}

function shortKey(k: PublicKey) {
  const s = k.toBase58();
  return `${s.slice(0, 4)}…${s.slice(-4)}`;
}
