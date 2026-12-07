/**
 * Direct-to-chain data source: Solana RPC and the program IDL, nothing else.
 * Reads market and batch accounts with getProgramAccounts (filtered by the
 * Anchor discriminator), decodes them with @anchor-lang/core, and builds
 * every transaction client-side with the Anchor program client.
 */
import { Program } from "@anchor-lang/core";
import { invalidTerms, redeemable as redeemableAmount } from "./invalid";
import { scheduleText, stakeCapView } from "./render";
import { SOL_USD_ACCOUNT } from "./constants";
import { shownStatus } from "./marketlist";
// bn.js directly: under Node (the agent tool) the CommonJS build of @anchor-lang/core does not expose BN as a named export.
import BN from "bn.js";
import {
  AccountInfo,
  ComputeBudgetProgram,
  Connection,
  SYSVAR_INSTRUCTIONS_PUBKEY,
  PublicKey,
  Transaction,
  TransactionInstruction,
} from "@solana/web3.js";
import idlJson from "../idl/predicant.json";
import type { Predicant } from "../idl/predicant";
import type { Action, CreateParams } from "./actions";
import { REDEEM_PER_TX } from "./actions";
import { config } from "./config";
import {
  DISCRIMINATORS,
  FEEDS,
  feedById,
  PRICE_UPDATE_V2_DISCRIMINATOR,
  PROGRAM_ID,
  PYTH_RECEIVER,
  SYSTEM_PROGRAM,
  TOKEN_2022_PROGRAM,
  TOKEN_PROGRAM,
  ATA_PROGRAM,
  TX_LIMIT,
  tradingEnd,
} from "./constants";
import { gather, gatheredLines } from "./attest";
import { addressBytes, bytesToHex, CMP_BY_INDEX, encodeEventSpec, eventId, hexToBytes } from "./eventspec";
import type { EventSpec } from "./eventspec";
import {
  marketDataUrl,
  MAX_PRICE_GAP_BPS,
  MIN_DAILY_VOLUME_USD,
  OPEN_PRICE_MAX_AGE_SECS,
  PRICE_SOURCE_NAMES,
  PRICE_SOURCES,
  PRICE_SPACING_SECS,
  PriceReading,
  priceCheck,
  priceEvidence,
  pythRuleView,
  volumeCheck,
  volumeEvidence,
} from "./price";
import { fmtScaled } from "./format";
import { ordersInBatches } from "./portfolio";
import { priceYes } from "./lmsr";
import * as pda from "./pda";
import { headline, marketTitle, ruleSymbolic, ruleText } from "./render";
import { decodeMarketTags, marketTagsPda, tagsSupported } from "./tags";
import { applyFilter, BuiltTx, DataSource } from "./source";
import type {
  BatchView,
  CheckJson,
  CmpName,
  EvidenceView,
  PriceReadingView,
  PriceReadingsView,
  ExplainerView,
  MetarLookupView,
  FeedView,
  HistoryPoint,
  MarketDetail,
  MarketFilter,
  MarketStatus,
  MarketView,
  Outcome,
  PortfolioView,
  PositionView,
  RuleKind,
  RuleView,
  SelectJson,
  SightingView,
  StreamMessage,
  WebResultName,
  WebSourceView,
  WitnessBoardView,
  WitnessPaymentView,
  WitnessView,
} from "./types";
import { addressHex, DEFAULT_MAX_OBLIGATION_SECS, WEB_RESULT_NAMES, webRuleView } from "./webproof";
import { CASH } from "./cash";
import { payoffsFromAccounts } from "./payoff";
import { mintFreezeAuthority, solPriceFrom } from "./warnings";

const STATUS_NAMES: MarketStatus[] = ["trading", "observed", "proposed", "voting", "settled"];
const OUTCOME_NAMES: Outcome[] = ["none", "yes", "no", "invalid"];
const ORDER_STATES = ["pending", "filled", "excluded", "claimed"] as const;

/* eslint-disable @typescript-eslint/no-explicit-any */
type Decoded = any;

/** Token balance markets are gone: anyone can move tokens into an account around the reading. Existing ones still settle. */
/**
 * create_market's spec and params as the Anchor coder takes them, built from the
 * same fields `eventId` hashes (rust-vectors.json checks the encoded bytes against
 * the Rust SDK's). Non-web markets pay no witness fee.
 */
export function createMarketArgs(eventSpec: EventSpec, p: CreateParams): { spec: Decoded; params: Decoded } {
  const r = eventSpec.rule;
  const rule =
    r.kind === "pyth_price"
      ? {
          pythPrice: {
            feedId: Array.from(hexToBytes(r.feedId)),
            expo: r.expo,
            mint: new PublicKey(r.mint),
            test:
              r.test.type === "level"
                ? { level: { cmp: { [r.test.cmp]: {} }, level: new BN(r.test.level.toString()) } }
                : r.test.type === "move"
                  ? { move: { bps: r.test.bps } }
                  : { range: { low: new BN(r.test.low.toString()), high: new BN(r.test.high.toString()) } },
            maxConfBps: r.maxConfBps,
            maxDelaySecs: r.maxDelaySecs,
            witnesses: r.witnesses.map((w) => Array.from(addressBytes(w))),
            threshold: r.threshold,
          },
        }
      : r.kind === "token_supply"
        ? { tokenSupply: { mint: new PublicKey(r.mint), cmp: { [r.cmp]: {} }, threshold: new BN(r.threshold.toString()) } }
        : r.kind === "token_balance"
          ? retiredBalance()
          : {
              webProof: {
                sources: r.sources.map((x) => ({ url: x.url, check: checkTo(x.check) })),
                sourcesNeeded: r.sourcesNeeded,
                witnesses: r.witnesses.map((w) => Array.from(addressBytes(w))),
                threshold: r.threshold,
                maxAgeSecs: r.maxAgeSecs,
                graceSecs: r.graceSecs,
                mode: r.mode === "before_deadline" ? { beforeDeadline: {} } : { finalResult: {} },
                observeAfter: new BN(r.observeAfter),
              },
            };
  const spec = { version: 1, rule, closeTs: new BN(eventSpec.closeTs) };
  const params = {
    b: new BN(p.b.toString()),
    initialPriceBps: p.initialPriceBps,
    feeBps: p.feeBps,
    batchSlots: p.batchSlots,
    challengeSlots: p.challengeSlots,
    keeperBounty: new BN(p.keeperBounty.toString()),
    maxVault: new BN(p.maxVault.toString()),
    witnessFee: new BN((r.kind === "web_proof" ? p.witnessFee : 0n).toString()),
    clearReward: new BN(p.clearReward.toString()),
    clearReserve: new BN(p.clearReserve.toString()),
    orderFee: new BN(p.orderFee.toString()),
  };
  return { spec, params };
}

function retiredBalance(): never {
  throw new Error("Token balance markets are retired; existing ones still trade and settle.");
}
const n = (x: BN | number | bigint | undefined | null): number => (x == null ? 0 : typeof x === "number" ? x : Number(x.toString()));
const s = (x: BN | bigint): string => x.toString();
const b64 = (bytes: readonly number[]) => Buffer.from(bytes).toString("base64");

function cmpName(c: Decoded): CmpName {
  const k = Object.keys(c ?? {})[0];
  return ((CMP_BY_INDEX as string[]).includes(k) ? k : "gte") as CmpName;
}

/** An i64 as a JSON number when it is exact in a double, otherwise as its decimal text. */
const i64 = (x: BN): number | string => {
  const t = x.toString();
  return Number.isSafeInteger(Number(t)) ? Number(t) : t;
};

function selectFrom(sel: Decoded): SelectJson {
  if (sel.pointer) return { type: "pointer", pointer: sel.pointer.pointer };
  const f = sel.find;
  return { type: "find", array: f.array, key: f.key, key_value: f.keyValue, field: f.field };
}

/** A decoded WebCheck in the shape view::check_json produces. */
export function checkFrom(c: Decoded): CheckJson {
  if (c.textContains) {
    const t = c.textContains;
    return { type: "text_contains", text: t.text, marker: t.marker, visible: !!t.visible, case_insensitive: !!t.caseInsensitive };
  }
  const j = c.json;
  const test = j.test.equals
    ? { type: "equals" as const, value: j.test.equals.value as string }
    : j.test.floor
      ? { type: "floor" as const, cmp: cmpName(j.test.floor.cmp), value: i64(j.test.floor.value) }
      : { type: "number" as const, cmp: cmpName(j.test.number.cmp), value: i64(j.test.number.value), decimals: j.test.number.decimals, allow_string: !!j.test.number.allowString };
  return { type: "json", guard: j.guard ? { select: selectFrom(j.guard.select), equals: j.guard.value } : null, select: selectFrom(j.select), test };
}

function selectTo(s: SelectJson): Decoded {
  return s.type === "pointer" ? { pointer: { pointer: s.pointer } } : { find: { array: s.array, key: s.key, keyValue: s.key_value, field: s.field } };
}

/** A check as the Anchor client's argument for WebCheck. */
export function checkTo(c: CheckJson): Decoded {
  if (c.type === "text_contains") return { textContains: { text: c.text, marker: c.marker, visible: c.visible, caseInsensitive: c.case_insensitive } };
  const test =
    c.test.type === "equals"
      ? { equals: { value: c.test.value } }
      : c.test.type === "floor"
        ? { floor: { cmp: { [c.test.cmp]: {} }, value: new BN(String(c.test.value)) } }
        : { number: { cmp: { [c.test.cmp]: {} }, value: new BN(String(c.test.value)), decimals: c.test.decimals, allowString: c.test.allow_string } };
  return { json: { guard: c.guard ? { select: selectTo(c.guard.select), value: c.guard.equals } : null, select: selectTo(c.select), test } };
}

const resultName = (r: number): WebResultName => (WEB_RESULT_NAMES[r] ?? "unknown") as WebResultName;

function sightingsFrom(list: Decoded[]): SightingView[] {
  return list.map((x) => ({
    witness: addressHex(Uint8Array.from(x.address)),
    fetched_at: n(x.sighting.fetchedAt),
    http_status: x.sighting.httpStatus,
    content_sha256: bytesToHex(Uint8Array.from(x.sighting.contentSha256)),
    extracted: x.sighting.extracted,
    signature: bytesToHex(Uint8Array.from(x.sighting.signature)),
  }));
}

/** Read the `amount` (offset 64) of an SPL token account or `supply` (36) of a mint. */
function readU64(data: Buffer | Uint8Array, offset: number): number {
  const b = Buffer.from(data);
  return b.length >= offset + 8 ? Number(b.readBigUInt64LE(offset)) : 0;
}

export function parsePriceUpdate(data: Uint8Array): { feedId: string; price: bigint; conf: bigint; expo: number; publishTime: number; prevPublishTime: number } | null {
  const b = Buffer.from(data);
  if (b.length < 8 + 32 + 1 + 60) return null;
  for (let i = 0; i < 8; i++) if (b[i] !== PRICE_UPDATE_V2_DISCRIMINATOR[i]) return null;
  let o = 8 + 32;
  if (b[o] === 1) o += 1;
  else if (b[o] === 0) o += 2; // Partial { num_signatures }
  else return null;
  const feedId = b.subarray(o, o + 32).toString("hex");
  o += 32;
  const price = b.readBigInt64LE(o);
  o += 8;
  const conf = b.readBigUInt64LE(o);
  o += 8;
  const expo = b.readInt32LE(o);
  o += 4;
  const publishTime = Number(b.readBigInt64LE(o));
  const prevPublishTime = Number(b.readBigInt64LE(o + 8));
  return { feedId, price, conf, expo, publishTime, prevPublishTime };
}

/**
 * The base64 data of every event Predicant itself logged, in order. Only
 * "Program data" lines written while Predicant is the program executing count
 * (tracked through the invoke/success/failed frames, as events.rs does), so
 * another program in the same transaction can't forge Predicant events.
 */
export function predicantEventData(logs: string[]): string[] {
  const me = PROGRAM_ID.toBase58();
  const stack: string[] = [];
  const out: string[] = [];
  for (const l of logs) {
    // Frame lines name a program id; "Program log: ..." text a program prints can't start with one.
    const m = /^Program ([1-9A-HJ-NP-Za-km-z]{32,44}) (invoke|success|failed)/.exec(l);
    if (m) {
      if (m[2] === "invoke") stack.push(m[1]);
      else stack.pop();
      continue;
    }
    if (l.startsWith("Program data: ") && stack[stack.length - 1] === me) out.push(l.slice("Program data: ".length).trim());
  }
  return out;
}

/** A price market's reading times: close, +30 s, +60 s. */
export { PRICE_SPACING_SECS };

/**
 * The reading slots a Pyth update can fill now (as the program checks them):
 * each slot takes the feed's first update at or after its time; a posted one
 * is replaced only by an earlier update while its window is open.
 */
export function postableSlots(m: MarketView, rd: PriceReadingsView | null | undefined, publishTime: number, prevPublishTime: number, now: number, slot: number): number[] {
  const end = m.close_ts + Number(m.rule.max_delay_secs);
  const out: number[] = [];
  for (let i = 0; i < 3; i++) {
    const at = m.close_ts + i * PRICE_SPACING_SECS;
    if (now < at || publishTime < at || publishTime > end) continue;
    const a = rd?.readings[i];
    if (!a || !a.posted) out.push(i);
    else if (slot < a.end_slot && (publishTime < a.publish_time || (prevPublishTime < at && !a.canonical && publishTime === a.publish_time))) out.push(i);
  }
  return out;
}

export function newProgram(connection: Connection): Program<Predicant> {
  const idl = { ...(idlJson as object), address: PROGRAM_ID.toBase58() } as unknown as Predicant;
  return new Program<Predicant>(idl, { connection } as never);
}

export interface TokenMeta {
  decimals: number;
  symbol?: string;
}

export class ChainSource implements DataSource {
  readonly kind = "chain" as const;
  readonly connection: Connection;
  readonly program: Program<Predicant>;
  private metaCache = new Map<string, TokenMeta | null>();
  /** Whether each collateral mint has a freeze authority (null: unreadable), read once per mint. */
  private freezeCache = new Map<string, boolean | null>();

  private async collateralFreeze(mints: PublicKey[]): Promise<Map<string, boolean | null>> {
    const missing = [...new Set(mints.map((k) => k.toBase58()))].filter((k) => !this.freezeCache.has(k));
    try {
      for (let i = 0; i < missing.length; i += 100) {
        const chunk = missing.slice(i, i + 100);
        const infos = await this.connection.getMultipleAccountsInfo(chunk.map((k) => new PublicKey(k)));
        chunk.forEach((k, j) => this.freezeCache.set(k, mintFreezeAuthority(infos[j]?.data)));
      }
    } catch {
      /* unknown: the warning is skipped */
    }
    return this.freezeCache;
  }
  private marketCache = new Map<string, MarketView>();

  constructor(connection?: Connection) {
    this.connection =
      connection ?? new Connection(config.rpcUrl, { commitment: "confirmed", wsEndpoint: config.rpcWsUrl });
    this.program = newProgram(this.connection);
  }

  // ------------------------------------------------------------------ decoding

  decodeMarket(
    address: PublicKey,
    data: Buffer,
    slot: number,
    extra: { vault?: number; openBatchOrders?: number; meta?: TokenMeta | null; freezable?: boolean | null } = {},
  ): MarketView {
    const m: Decoded = this.program.coder.accounts.decode("market", data);
    const key = Object.keys(m.rule)[0];
    const r = m.rule[key];
    let kind: RuleKind;
    let rule: RuleView;
    if (key === "pythPrice") {
      kind = "pyth_price";
      const tk = Object.keys(r.test ?? {})[0];
      const t = r.test[tk];
      const test =
        tk === "move"
          ? { type: "move" as const, bps: Number(t.bps) }
          : tk === "range"
            ? { type: "range" as const, low: s(t.low), high: s(t.high) }
            : { type: "level" as const, cmp: cmpName(t.cmp), level: s(t.level) };
      rule = pythRuleView({
        feed_id: bytesToHex(Uint8Array.from(r.feedId)),
        expo: r.expo,
        mint: r.mint.toBase58(),
        test,
        max_conf_bps: r.maxConfBps,
        max_delay_secs: r.maxDelaySecs,
        witnesses: (r.witnesses as number[][]).map((w) => addressHex(Uint8Array.from(w))),
        threshold: r.threshold,
      }) as unknown as RuleView;
    } else if (key === "tokenSupply" || key === "tokenBalance") {
      kind = key === "tokenSupply" ? "token_supply" : "token_balance";
      rule = { cmp: cmpName(r.cmp), threshold: n(r.threshold) };
      if (key === "tokenSupply") rule.mint = r.mint.toBase58();
      else rule.account = r.account.toBase58();
      if (extra.meta) {
        rule.token_decimals = extra.meta.decimals;
        if (extra.meta.symbol) rule.token_symbol = extra.meta.symbol;
      }
    } else if (key === "webProof") {
      kind = "web_proof";
      const mode = Object.keys(r.mode ?? {})[0] === "beforeDeadline" ? "before_deadline" : "final_result";
      rule = webRuleView({
        sources: (r.sources as Decoded[]).map((x) => ({ url: x.url as string, check: checkFrom(x.check) })),
        sources_needed: r.sourcesNeeded,
        witnesses: (r.witnesses as number[][]).map((w) => addressHex(Uint8Array.from(w))),
        threshold: r.threshold,
        max_age_secs: r.maxAgeSecs,
        grace_secs: r.graceSecs,
        mode,
        observe_after: n(r.observeAfter),
      }) as unknown as RuleView;
    } else {
      kind = "question";
      rule = { text: r.text, source: r.source, proposal_bond: n(r.proposalBond), retired: true };
    }
    const closeTs = n(m.closeTs);
    const qYes = Number(s(m.qYes));
    const qNo = Number(s(m.qNo));
    const b = n(m.b);
    const status = STATUS_NAMES[m.status] ?? "trading";
    const isQuestion = kind === "question";
    const end = tradingEnd(
      closeTs,
      m.batchSlots,
      kind === "web_proof" && (rule as { mode?: string }).mode === "final_result" ? (rule as { observe_after?: number }).observe_after : undefined,
      n(m.tradingEndTs ?? 0),
    );
    return {
      address: address.toBase58(),
      event_id: bytesToHex(Uint8Array.from(m.eventId)),
      creator: m.creator.toBase58(),
      title: marketTitle(kind, rule, closeTs, kind === "pyth_price" ? { open_price: s(m.openPrice), open_publish_time: n(m.openPublishTime) } : {}),
      rule_kind: kind,
      rule,
      rule_text: ruleText(kind, rule, closeTs, n(m.priceAvgTs ?? 0) === 0 || kind === "question"),
      rule_symbolic: ruleSymbolic(kind, rule, closeTs, n(m.createdTs)),
      close_ts: closeTs,
      trading_end: end,
      trading_end_ts: n(m.tradingEndTs ?? 0) > 0 ? n(m.tradingEndTs) : null,
      schedule_text: scheduleText(closeTs, n(m.tradingEndTs ?? 0)),
      created_ts: n(m.createdTs),
      // As the gateway shows it: "never_opened" once an unopened market is past its end of trading.
      status: shownStatus(status, !!m.opened, end, Math.floor(Date.now() / 1000)),
      outcome: OUTCOME_NAMES[m.outcome] ?? "none",
      price_yes: priceYes({ qYes, qNo, b }),
      invalid: invalidTerms({
        status,
        outcome: OUTCOME_NAMES[m.outcome] ?? "none",
        rule_kind: kind,
        price_avg_ppm: Number(m.priceAvgPpm ?? 0),
        price_avg_ts: n(m.priceAvgTs ?? 0),
        invalid_yes_ppm: Number(m.invalidYesPpm ?? 0),
      }),
      q_yes: s(m.qYes),
      q_no: s(m.qNo),
      b,
      subsidy: n(m.subsidy),
      initial_price_bps: m.initialPriceBps,
      fee_bps: m.feeBps,
      batch_slots: m.batchSlots,
      challenge_slots: m.challengeSlots,
      keeper_bounty: n(m.keeperBounty),
      max_vault: s(m.maxVault) === "18446744073709551615" ? null : n(m.maxVault),
      stake_cap: stakeCapView(kind, rule, n(m.stakeCap ?? 0), n(m.quorumStake ?? 0), m.collateralDecimals),
      volume: n(m.volume),
      trades: n(m.trades),
      collateral_mint: m.collateralMint.toBase58(),
      collateral_decimals: m.collateralDecimals,
      collateral_program: m.collateralProgram.toBase58(),
      collateral_freezable: extra.freezable ?? null,
      yes_mint: m.yesMint.toBase58(),
      no_mint: m.noMint.toBase58(),
      vault_balance: extra.vault ?? 0,
      open_batch: m.openBatchLive
        ? { id: n(m.nextBatchId) - 1, close_slot: n(m.openBatchCloseSlot), orders: extra.openBatchOrders ?? 0 }
        : null,
      next_batch_id: n(m.nextBatchId),
      next_to_clear: n(m.nextToClear),
      observation: m.hasObservation
        ? {
            value: Number(s(m.obsValue)),
            value_display: kind === "pyth_price" ? fmtScaled(BigInt(s(m.obsValue)), Number(rule.expo)) : undefined,
            publish_time: n(m.obsPublishTime),
            by: m.obsBy.toBase58(),
            challenge_end_slot: n(m.challengeEndSlot),
          }
        : null,
      retired: isQuestion || undefined,
      opened: !!m.opened,
      witness_fee: n(m.witnessFee),
      witness_budget: n(m.witnessBudget),
      clear_reward: n(m.clearReward),
      clear_budget: n(m.clearBudget),
      order_fee: n(m.orderFee),
      obs_first_fetched: n(m.obsFirstFetched),
      ...(kind === "pyth_price"
        ? {
            volume_checked_ts: n(m.volumeCheckedTs),
            open_price: s(m.openPrice),
            open_price_display: n(m.openPublishTime) > 0 ? fmtScaled(BigInt(s(m.openPrice)), Number(rule.expo)) : null,
            open_publish_time: n(m.openPublishTime),
          }
        : {}),
      slot,
    } as MarketView;
  }

  decodeBatch(address: PublicKey, data: Buffer): BatchView {
    const b: Decoded = this.program.coder.accounts.decode("batch", data);
    const cleared = b.status === 1;
    const py = n(b.priceYesE12);
    const pn = n(b.priceNoE12);
    return {
      address: address.toBase58(),
      market: b.market.toBase58(),
      id: n(b.id),
      status: cleared ? "cleared" : "open",
      open_slot: n(b.openSlot),
      close_slot: n(b.closeSlot),
      cleared_slot: n(b.clearedSlot),
      price_yes: cleared && py > 0 ? py / 1e12 : null,
      price_no: cleared && pn > 0 ? pn / 1e12 : null,
      orders: (b.orders as Decoded[]).map((o, index) => ({
        index,
        owner: o.owner.toBase58(),
        side: o.side === 1 ? "yes" : "no",
        action: o.isBuy ? "buy" : "sell",
        shares: n(o.shares),
        limit: n(o.limit),
        state: ORDER_STATES[o.state] ?? "pending",
        amount: n(o.amount),
        fee: n(o.fee),
      })),
    };
  }

  // ------------------------------------------------------------------ reads

  private async tokenMeta(targets: PublicKey[], kind: "account" | "mint"): Promise<(TokenMeta | null)[]> {
    const out: (TokenMeta | null)[] = targets.map((t) => this.metaCache.get(`${kind}:${t.toBase58()}`) ?? null);
    const missing = targets.filter((t) => !this.metaCache.has(`${kind}:${t.toBase58()}`));
    if (!missing.length) return out;
    const infos = await this.connection.getMultipleAccountsInfo(missing);
    const mints = infos.map((info) => (info && kind === "account" ? new PublicKey(info.data.subarray(0, 32)) : null));
    const mintKeys = kind === "mint" ? missing : (mints.filter(Boolean) as PublicKey[]);
    const mintInfos = kind === "mint" ? infos : mintKeys.length ? await this.connection.getMultipleAccountsInfo(mintKeys) : [];
    const decimalsOf = new Map<string, number>();
    mintKeys.forEach((k, i) => {
      const info = mintInfos[i];
      if (info && info.data.length > 44) decimalsOf.set(k.toBase58(), info.data[44]);
    });
    missing.forEach((t, i) => {
      const mint = kind === "mint" ? t : mints[i];
      const dec = mint ? decimalsOf.get(mint.toBase58()) : undefined;
      const meta: TokenMeta | null =
        dec === undefined ? null : { decimals: dec, symbol: mint && config.collateralMint === mint.toBase58() ? CASH : undefined };
      this.metaCache.set(`${kind}:${t.toBase58()}`, meta);
    });
    return targets.map((t) => this.metaCache.get(`${kind}:${t.toBase58()}`) ?? null);
  }

  /** Accounts that didn't decode (an older or newer layout), warned about once each. */
  private undecodable = new Set<string>();

  private warnUndecodable(address: PublicKey, err: unknown) {
    const k = address.toBase58();
    if (this.undecodable.has(k)) return;
    this.undecodable.add(k);
    console.warn(`Skipping market account ${k}: it doesn't decode with this app's program layout.`, err);
  }

  private async decodeMany(all: Array<{ pubkey: PublicKey; account: AccountInfo<Buffer> }>, slot: number): Promise<MarketView[]> {
    // One account this app can't read (an older layout, say) must not hide every other market.
    const accounts: typeof all = [];
    const decoded: Decoded[] = [];
    for (const a of all) {
      try {
        decoded.push(this.program.coder.accounts.decode("market", a.account.data));
        accounts.push(a);
      } catch (e) {
        this.warnUndecodable(a.pubkey, e);
      }
    }
    const vaults = accounts.map((a) => pda.vaultPda(a.pubkey));
    const openBatches = accounts.map((a, i) =>
      decoded[i].openBatchLive ? pda.batchPda(a.pubkey, BigInt(decoded[i].nextBatchId.toString()) - 1n) : null,
    );
    const lookups = [...vaults, ...(openBatches.filter(Boolean) as PublicKey[])];
    const infos: (AccountInfo<Buffer> | null)[] = [];
    for (let i = 0; i < lookups.length; i += 100) infos.push(...(await this.connection.getMultipleAccountsInfo(lookups.slice(i, i + 100))));
    const vaultAmounts = infos.slice(0, vaults.length).map((info) => (info ? readU64(info.data, 64) : 0));
    const batchInfos = infos.slice(vaults.length);
    let bi = 0;
    const openCounts = openBatches.map((k) => {
      if (!k) return 0;
      const info = batchInfos[bi++];
      if (!info) return 0;
      try {
        return (this.program.coder.accounts.decode("batch", info.data) as Decoded).orders.length as number;
      } catch {
        return 0;
      }
    });
    // Token decimals for balance and supply rules, so amounts read in whole tokens.
    const balanceTargets = decoded.map((d) => d.rule.tokenBalance?.account as PublicKey | undefined);
    const supplyTargets = decoded.map((d) => d.rule.tokenSupply?.mint as PublicKey | undefined);
    const tagsOf = await this.tagsFor(accounts.map((a) => a.pubkey));
    const accMeta = await this.tokenMeta(balanceTargets.filter(Boolean) as PublicKey[], "account").catch(() => []);
    const mintMeta = await this.tokenMeta(supplyTargets.filter(Boolean) as PublicKey[], "mint").catch(() => []);
    const freeze = await this.collateralFreeze(decoded.map((d) => d.collateralMint as PublicKey));
    let ai = 0;
    let mi = 0;
    const views: MarketView[] = [];
    accounts.forEach((a, i) => {
      const meta = balanceTargets[i] ? accMeta[ai++] : supplyTargets[i] ? mintMeta[mi++] : undefined;
      try {
        const freezable = freeze.get((decoded[i].collateralMint as PublicKey).toBase58()) ?? null;
        const view = this.decodeMarket(a.pubkey, a.account.data, slot, { vault: vaultAmounts[i], openBatchOrders: openCounts[i], meta, freezable });
        view.tags = tagsOf.get(view.address) ?? [];
        this.marketCache.set(view.address, view);
        views.push(view);
      } catch (e) {
        this.warnUndecodable(a.pubkey, e);
      }
    });
    return views;
  }

  /**
   * Tags of these markets: one getProgramAccounts for a list, the tags
   * account itself for one market. None (or a program from before tags, or
   * an RPC error) reads as untagged.
   */
  private async tagsFor(markets: PublicKey[]): Promise<Map<string, string[]>> {
    const out = new Map<string, string[]>();
    try {
      if (markets.length === 1) {
        const pda = marketTagsPda(markets[0]);
        const info = await this.connection.getAccountInfo(pda);
        const t = info && info.owner.equals(PROGRAM_ID) ? decodeMarketTags(info.data) : null;
        if (t && t.market === markets[0].toBase58()) out.set(t.market, t.tags);
      } else if (markets.length > 1) {
        const accounts = await this.connection.getProgramAccounts(PROGRAM_ID, {
          filters: [{ memcmp: { offset: 0, bytes: b64(DISCRIMINATORS.marketTags), encoding: "base64" } }],
        });
        for (const a of accounts) {
          const t = decodeMarketTags(a.account.data);
          // Only the market's own tags account counts.
          if (t && marketTagsPda(new PublicKey(t.market)).equals(a.pubkey)) out.set(t.market, t.tags);
        }
      }
    } catch {
      /* untagged */
    }
    return out;
  }

  /** Whether the deployed program takes tag_market (read once from its code). */
  tagsSupported(): Promise<boolean> {
    return tagsSupported(this.connection);
  }

  async slot(): Promise<number> {
    return this.connection.getSlot("processed");
  }

  async listMarkets(filter: MarketFilter) {
    const ctx = await this.connection.getProgramAccounts(PROGRAM_ID, {
      withContext: true,
      filters: [{ memcmp: { offset: 0, bytes: b64(DISCRIMINATORS.market), encoding: "base64" } }],
    });
    const markets = await this.decodeMany(ctx.value as never, ctx.context.slot);
    return { slot: ctx.context.slot, markets: applyFilter(markets.filter((m) => (m as MarketView & { opened?: boolean }).opened !== false), filter) };
  }

  async batchesFor(market: PublicKey): Promise<BatchView[]> {
    const accounts = await this.connection.getProgramAccounts(PROGRAM_ID, {
      filters: [
        { memcmp: { offset: 0, bytes: b64(DISCRIMINATORS.batch), encoding: "base64" } },
        { memcmp: { offset: 8, bytes: market.toBase58() } },
      ],
    });
    return accounts.map((a) => this.decodeBatch(a.pubkey, a.account.data)).sort((x, y) => y.id - x.id);
  }

  async getMarket(address: string): Promise<MarketDetail> {
    const key = new PublicKey(address);
    const res = await this.connection.getAccountInfoAndContext(key);
    if (!res.value) throw new Error("No market at this address on this cluster.");
    const [market] = await this.decodeMany([{ pubkey: key, account: res.value }], res.context.slot);
    if (!market) throw new Error("This account can't be read as a market by this version of the app.");
    const [batches, evidence, readings] = await Promise.all([
      this.batchesFor(key),
      market.rule_kind === "web_proof" ? this.evidence(market) : Promise.resolve(undefined),
      market.rule_kind === "pyth_price" ? this.priceReadings(market) : Promise.resolve(undefined),
    ]);
    if (evidence !== undefined) market.evidence = evidence;
    if (readings !== undefined) market.price_readings = readings;
    if (market.open_batch) {
      const open = batches.find((b) => b.id === market.open_batch!.id);
      if (open) market.open_batch.orders = open.orders.length;
    }
    return { slot: res.context.slot, market, batches };
  }

  /**
   * Price history from the program's BatchCleared events (in the market's
   * recent transaction logs); falls back to the batch accounts still on chain.
   */
  async history(address: string): Promise<HistoryPoint[]> {
    const key = new PublicKey(address);
    try {
      const sigs = await this.connection.getSignaturesForAddress(key, { limit: 60 });
      const ok = sigs.filter((x) => !x.err);
      const txs = await transactionLogs(this.connection.rpcEndpoint, ok.map((x) => x.signature));
      const points: HistoryPoint[] = [];
      txs.forEach((tx, i) => {
        for (const data of predicantEventData(tx?.meta?.logMessages ?? [])) {
          try {
            const ev = this.program.coder.events.decode(data) as Decoded;
            if (ev && /batchcleared/i.test(ev.name) && ev.data.market.toBase58() === address) {
              points.push({
                slot: tx!.slot,
                ts: tx!.blockTime ?? ok[i].blockTime ?? 0,
                price_yes: n(ev.data.marginalYesE12) / 1e12,
                volume: n(ev.data.volume),
              });
            }
          } catch {
            /* not one of ours */
          }
        }
      });
      if (points.length) return points.sort((a, b) => a.slot - b.slot);
    } catch {
      /* fall through */
    }
    const batches = await this.batchesFor(key);
    return batches
      .filter((b) => b.status === "cleared" && (b.price_yes != null || b.price_no != null))
      .map((b) => ({ slot: b.cleared_slot, ts: 0, price_yes: b.price_yes ?? 1 - (b.price_no ?? 0.5), volume: 0 }))
      .sort((a, b) => a.slot - b.slot);
  }

  async portfolio(owner: string): Promise<PortfolioView> {
    const me = new PublicKey(owner);
    const { slot, markets } = await this.listMarkets({});
    const byMint = new Map<string, { m: MarketView; side: "yes" | "no" }>();
    for (const m of markets) {
      byMint.set(m.yes_mint, { m, side: "yes" });
      byMint.set(m.no_mint, { m, side: "no" });
    }
    const held = new Map<string, { yes: number; no: number }>();
    const accs = await this.connection.getTokenAccountsByOwner(me, { programId: TOKEN_2022_PROGRAM });
    for (const a of accs.value) {
      const mint = new PublicKey(a.account.data.subarray(0, 32)).toBase58();
      const hit = byMint.get(mint);
      if (!hit) continue;
      const amount = readU64(a.account.data, 64);
      const h = held.get(hit.m.address) ?? { yes: 0, no: 0 };
      h[hit.side] += amount;
      held.set(hit.m.address, h);
    }
    const positions: PositionView[] = [];
    for (const m of markets) {
      const h = held.get(m.address);
      if (!h || (!h.yes && !h.no)) continue;
      const redeemable = redeemableAmount(m, h.yes, h.no);
      positions.push({ market: m.address, title: headline(m), yes: h.yes, no: h.no, status: m.status, outcome: m.outcome, redeemable });
    }
    let usdc = 0;
    const mint = config.collateralMint ?? markets[0]?.collateral_mint;
    if (mint) {
      const info = await this.connection.getAccountInfo(pda.ata(me, new PublicKey(mint), TOKEN_PROGRAM));
      if (info) usdc = readU64(info.data, 64);
    }
    // Orders of this owner in cleared batches that are not delivered yet.
    const batchAccounts = await this.connection.getProgramAccounts(PROGRAM_ID, {
      filters: [{ memcmp: { offset: 0, bytes: b64(DISCRIMINATORS.batch), encoding: "base64" } }],
    });
    const unclaimed: PortfolioView["unclaimed"] = [];
    const pending: PortfolioView["pending"] = [];
    for (const a of batchAccounts) {
      const b = this.decodeBatch(a.pubkey, a.account.data);
      const known = markets.find((x) => x.address === b.market);
      const mine = ordersInBatches(owner, b.market, known ? headline(known) : b.market, [b]);
      unclaimed.push(...mine.unclaimed);
      pending.push(...mine.pending);
    }
    return { slot, positions, usdc, unclaimed, pending };
  }

  async feeds(): Promise<FeedView[]> {
    const infos = await this.connection.getMultipleAccountsInfo(FEEDS.map((f) => new PublicKey(f.account)));
    const out: FeedView[] = [];
    infos.forEach((info, i) => {
      if (!info || !info.owner.equals(PYTH_RECEIVER)) return;
      const r = parsePriceUpdate(info.data);
      if (!r) return;
      out.push({ symbol: FEEDS[i].symbol, feed_id: r.feedId, account: FEEDS[i].account, price: Number(r.price) * 10 ** r.expo, publish_time: r.publishTime });
    });
    return out;
  }

  decodeEvidence(data: Buffer): EvidenceView {
    const r: Decoded = this.program.coder.accounts.decode("webProofRecord", data);
    const outcome = r.claim === 1 ? "yes" : "no";
    const evidence = (r.evidence as Decoded[]).map((e) => ({ source: e.source as number, sightings: sightingsFrom(e.sightings) }));
    const complete = !!r.complete;
    return {
      claim: resultName(r.claim),
      claim_outcome: outcome,
      sightings: evidence[0]?.sightings ?? [],
      evidence,
      complete,
      challenge_source: r.challenged ? (r.challengeSource as number) : null,
      posted_by: r.postedBy.toBase58(),
      posted_slot: n(r.postedSlot),
      posted_ts: n(r.postedTs),
      challenged: !!r.challenged,
      challenger: r.challenged ? r.challenger.toBase58() : null,
      challenged_ts: n(r.challengedTs),
      challenge_sightings: sightingsFrom(r.challengeSightings),
      settles: r.challenged ? "invalid" : complete ? outcome : "waiting for more sources",
    };
  }

  /** The appended Market fields (witness pay, clearing reward, placement fee), read from chain. */
  async marketExtras(address: string): Promise<Pick<MarketView, "witness_fee" | "witness_budget" | "clear_reward" | "clear_budget" | "order_fee" | "obs_first_fetched"> | null> {
    const info = await this.connection.getAccountInfo(new PublicKey(address));
    if (!info) return null;
    const m: Decoded = this.program.coder.accounts.decode("market", info.data);
    return {
      witness_fee: n(m.witnessFee),
      witness_budget: n(m.witnessBudget),
      clear_reward: n(m.clearReward),
      clear_budget: n(m.clearBudget),
      order_fee: n(m.orderFee),
      obs_first_fetched: n(m.obsFirstFetched),
    };
  }

  /** Which listed witnesses have been paid for this market (their witness-pay receipt exists). */
  async witnessPayments(m: MarketView): Promise<WitnessPaymentView[]> {
    const witnesses = (m.rule.witnesses as string[] | undefined) ?? [];
    if (!witnesses.length) return [];
    const market = new PublicKey(m.address);
    const receipts = witnesses.map((w) => pda.witnessPayReceiptPda(market, w));
    const infos = await this.connection.getMultipleAccountsInfo(receipts);
    return witnesses.map((w, i) => ({ address: w, receipt: receipts[i].toBase58(), paid: !!infos[i] }));
  }

  /** A price market's readings account, decoded (null before the first reading). */
  async priceReadings(m: MarketView): Promise<PriceReadingsView | null> {
    const info = await this.connection.getAccountInfo(pda.priceReadingsPda(new PublicKey(m.address)));
    if (!info) return null;
    const r: Decoded = this.program.coder.accounts.decode("priceReadings", info.data);
    const expo = Number(m.rule.expo);
    const readings: PriceReadingView[] = (r.anchors as Decoded[]).map((a, i) => ({
      at: m.close_ts + i * PRICE_SPACING_SECS,
      posted: !!a.posted,
      canonical: !!a.canonical,
      price: s(a.price),
      price_display: a.posted ? fmtScaled(BigInt(s(a.price)), expo) : null,
      publish_time: n(a.publishTime),
      end_slot: n(a.endSlot),
      by: a.posted ? a.by.toBase58() : null,
    }));
    let median: number | null = null;
    if (readings.every((x) => x.posted)) {
      const idx = [0, 1, 2].sort((x, y) => {
        const d = BigInt(readings[x].price) - BigInt(readings[y].price);
        return d < 0n ? -1 : d > 0n ? 1 : x - y;
      });
      median = idx[1];
    }
    return { readings, median_index: median };
  }

  async evidence(m: MarketView): Promise<EvidenceView | null> {
    const info = await this.connection.getAccountInfo(pda.webProofPda(new PublicKey(m.address)));
    return info ? this.decodeEvidence(info.data) : null;
  }

  decodeWitness(account: PublicKey, data: Buffer): WitnessView {
    const w: Decoded = this.program.coder.accounts.decode("witness", data);
    const unbond = n(w.unbondAtSlot);
    return {
      address: addressHex(Uint8Array.from(w.address)),
      account: account.toBase58(),
      operator: w.operator.toBase58(),
      name: w.name,
      endpoint: w.endpoint,
      stake: n(w.stake),
      registered_slot: n(w.registeredSlot),
      unbond_at_slot: unbond,
      slashed: !!w.slashed,
      attestations: n(w.attestations),
      last_attested_slot: n(w.lastAttestedSlot),
      active: !w.slashed && unbond === 0,
      obligations_until: n(w.obligationsUntil),
      max_obligation_secs: n(w.maxObligationSecs) || DEFAULT_MAX_OBLIGATION_SECS,
    };
  }

  async witnesses(): Promise<WitnessView[]> {
    const accounts = await this.connection.getProgramAccounts(PROGRAM_ID, {
      filters: [{ memcmp: { offset: 0, bytes: b64(DISCRIMINATORS.witness), encoding: "base64" } }],
    });
    return accounts.map((a) => this.decodeWitness(a.pubkey, a.account.data)).sort((x, y) => x.registered_slot - y.registered_slot);
  }

  /**
   * The Witnesses page straight from Solana: the registry, every market (opened
   * or not), and the witness-pay receipts of web markets for earnings (one fee
   * per receipt). Without an event index there are no payment times or results;
   * if the receipts can't be read, earnings are unknown rather than zero.
   */
  async witnessBoard(): Promise<WitnessBoardView> {
    const [witnesses, ctx, feeds] = await Promise.all([
      this.witnesses(),
      this.connection.getProgramAccounts(PROGRAM_ID, {
        withContext: true,
        filters: [{ memcmp: { offset: 0, bytes: b64(DISCRIMINATORS.market), encoding: "base64" } }],
      }),
      this.feeds().catch(() => null),
    ]);
    const markets = await this.decodeMany(ctx.value as never, ctx.context.slot);
    let paid: Map<string, Set<string>> | null = null;
    try {
      paid = await this.paidReceipts(markets);
    } catch {
      paid = null;
    }
    const payoffs = payoffsFromAccounts(witnesses, markets, paid);
    return {
      slot: ctx.context.slot,
      sol_usd: solPriceFrom(feeds),
      earnings: paid ? "receipts" : "none",
      witnesses: witnesses.map((w) => ({ ...w, payoff: payoffs.get(w.address.toLowerCase()) })),
    };
  }

  /** Receipts beyond this many are not read (earnings then show as unknown). */
  static readonly MAX_RECEIPTS = 2000;

  /** Market → listed 0x addresses whose witness-pay receipt exists (web markets that fund a fee). */
  private async paidReceipts(markets: MarketView[]): Promise<Map<string, Set<string>>> {
    const pairs: Array<[string, string]> = [];
    for (const m of markets) {
      if (m.rule_kind !== "web_proof" || !(m.witness_fee ?? 0)) continue;
      for (const w of (m.rule.witnesses as string[] | undefined) ?? []) pairs.push([m.address, w]);
    }
    if (pairs.length > ChainSource.MAX_RECEIPTS) throw new Error("too many receipts to read");
    const keys = pairs.map(([m, w]) => pda.witnessPayReceiptPda(new PublicKey(m), w));
    const out = new Map<string, Set<string>>();
    for (let i = 0; i < keys.length; i += 100) {
      const infos = await this.connection.getMultipleAccountsInfo(keys.slice(i, i + 100));
      infos.forEach((info, j) => {
        if (!info) return;
        const [m, w] = pairs[i + j];
        let set = out.get(m);
        if (!set) out.set(m, (set = new Set()));
        set.add(w.toLowerCase());
      });
    }
    return out;
  }

  decodeSource(account: PublicKey, data: Buffer): WebSourceView {
    const x: Decoded = this.program.coder.accounts.decode("webSource", data);
    const c = (x.sightings as BN[]).map(n);
    return {
      host: x.host,
      account: account.toBase58(),
      proofs: n(x.proofs),
      sightings: { holds: c[1] ?? 0, does_not_hold: c[2] ?? 0, malformed: c[3] ?? 0, fetch_failed: c[4] ?? 0 },
      disagreements: n(x.disagreements),
      retractions: n(x.retractions),
      first_seen_slot: n(x.firstSeenSlot),
      last_seen_slot: n(x.lastSeenSlot),
    };
  }

  async sources(): Promise<WebSourceView[]> {
    const accounts = await this.connection.getProgramAccounts(PROGRAM_ID, {
      filters: [{ memcmp: { offset: 0, bytes: b64(DISCRIMINATORS.webSource), encoding: "base64" } }],
    });
    return accounts.map((a) => this.decodeSource(a.pubkey, a.account.data)).sort((a, b) => b.proofs - a.proofs || a.host.localeCompare(b.host));
  }

  /** aviationweather.gov can't be read from a browser; without a gateway there's no report to show. */
  async metarReports(): Promise<MetarLookupView | null> {
    return null;
  }

  /** Descriptions are written by a gateway; straight from Solana there is none. */
  async explainer(): Promise<ExplainerView | null> {
    return null;
  }

  subscribe(onMessage: (m: StreamMessage) => void): () => void {
    let id: number | null = null;
    try {
      id = this.connection.onProgramAccountChange(
        PROGRAM_ID,
        (info, ctx) => {
          const data = info.accountInfo.data;
          const isMarket = DISCRIMINATORS.market.every((x, i) => data[i] === x);
          const isBatch = DISCRIMINATORS.batch.every((x, i) => data[i] === x);
          const isRecord = DISCRIMINATORS.webProofRecord.every((x, i) => data[i] === x);
          if (isMarket) onMessage({ type: "market", market: info.accountId.toBase58(), slot: ctx.slot });
          else if (isRecord) onMessage({ type: "web_proven", market: new PublicKey(data.subarray(8, 40)).toBase58(), slot: ctx.slot });
          else if (isBatch) {
            const market = new PublicKey(data.subarray(8, 40)).toBase58();
            const cleared = data.length > 0 && (() => {
              try {
                return (this.program.coder.accounts.decode("batch", data) as Decoded).status === 1;
              } catch {
                return false;
              }
            })();
            onMessage({ type: cleared ? "batch_cleared" : "order_placed", market, slot: ctx.slot, batch: info.accountId.toBase58() });
          }
        },
        { commitment: "confirmed" },
      );
    } catch {
      id = null;
    }
    return () => {
      if (id !== null) void this.connection.removeProgramAccountChangeListener(id).catch(() => undefined);
    };
  }

  // ------------------------------------------------------------------ writes

  async build(action: Action): Promise<BuiltTx> {
    const groups = await this.instructions(action);
    const feePayer = new PublicKey(
      action.type === "order" || action.type === "sets" || action.type === "redeem" || action.type === "redeem_many"
        ? action.owner
        : action.type === "claim"
          ? action.payer
          : action.type === "observe"
            ? action.observer
            : action.type === "settle"
              ? action.settler
              : action.type === "check_volume" || action.type === "open_price"
                ? action.submitter
                : action.creator,
    );
    // No blockhash here: signAndSend (send.ts) sets a fresh one from the gateway's relay or
    // the RPC just before signing, so fetching one now would only cost a public RPC call
    // (and fail with 429 when it's busy).
    const transactions = groups.map((ixs) => {
      const tx = new Transaction({ feePayer });
      tx.add(...ixs);
      return tx;
    });
    const extra: Record<string, unknown> = { ...(this.lastExtra ?? {}) };
    this.lastExtra = null;
    if (action.type === "create") {
      extra.market = pda.marketPda(eventId(action.spec), new PublicKey(action.creator)).toBase58();
      extra.event_id = bytesToHex(eventId(action.spec));
    }
    return { transactions, message: (await import("./actions")).describe(action), extra };
  }

  /** Instructions for an action, grouped into transactions. */
  async instructions(a: Action): Promise<TransactionInstruction[][]> {
    const methods = this.program.methods as Decoded;
    const marketKeys = (m: MarketView) => {
      const market = new PublicKey(m.address);
      const collateralMint = new PublicKey(m.collateral_mint);
      const collateralProgram = new PublicKey((m as MarketView & { collateral_program?: string }).collateral_program ?? TOKEN_PROGRAM);
      return {
        market,
        collateralMint,
        collateralProgram,
        yesMint: new PublicKey(m.yes_mint),
        noMint: new PublicKey(m.no_mint),
        collateralAta: (owner: PublicKey) => pda.ata(owner, collateralMint, collateralProgram),
      };
    };
    const ensureAta = (payer: PublicKey, owner: PublicKey, mint: PublicKey, program: PublicKey) =>
      new TransactionInstruction({
        programId: ATA_PROGRAM,
        keys: [
          { pubkey: payer, isSigner: true, isWritable: true },
          { pubkey: pda.ata(owner, mint, program), isSigner: false, isWritable: true },
          { pubkey: owner, isSigner: false, isWritable: false },
          { pubkey: mint, isSigner: false, isWritable: false },
          { pubkey: SYSTEM_PROGRAM, isSigner: false, isWritable: false },
          { pubkey: program, isSigner: false, isWritable: false },
        ],
        data: Buffer.from([1]),
      });

    switch (a.type) {
      case "order": {
        const k = marketKeys(a.market);
        const owner = new PublicKey(a.owner);
        const side = a.side === "yes" ? 1 : 2;
        const isBuy = a.action === "buy";
        const outcomeMint = side === 1 ? k.yesMint : k.noMint;
        // Every order pays the placement fee from the owner's collateral account,
        // so a sell passes it too when the market charges one.
        const paysFee = isBuy || (a.market.order_fee ?? 0) > 0;
        const ix = await methods
          .placeOrder(new BN(a.batchId), side, isBuy, new BN(a.shares.toString()), new BN(a.limit.toString()))
          .accountsStrict({
            owner,
            market: k.market,
            batch: pda.batchPda(k.market, BigInt(a.batchId)),
            collateralMint: k.collateralMint,
            vault: pda.vaultPda(k.market),
            escrow: pda.escrowPda(k.market),
            ownerCollateral: paysFee ? k.collateralAta(owner) : null,
            outcomeMint: isBuy ? null : outcomeMint,
            ownerOutcome: isBuy ? null : pda.outcomeAta(owner, outcomeMint),
            escrowOutcome: isBuy ? null : side === 1 ? pda.escrowYesPda(k.market) : pda.escrowNoPda(k.market),
            collateralProgram: k.collateralProgram,
            outcomeProgram: TOKEN_2022_PROGRAM,
            systemProgram: SYSTEM_PROGRAM,
          })
          .instruction();
        return [[ix]];
      }
      case "claim": {
        const k = marketKeys(a.market);
        const owner = new PublicKey(a.owner);
        const outcomeMint = a.side === "yes" ? k.yesMint : k.noMint;
        const ix = await methods
          .claimOrder(a.index)
          .accountsStrict({
            payer: new PublicKey(a.payer),
            market: k.market,
            batch: pda.batchPda(k.market, BigInt(a.batchId)),
            owner,
            collateralMint: k.collateralMint,
            outcomeMint,
            ownerCollateral: k.collateralAta(owner),
            ownerOutcome: pda.outcomeAta(owner, outcomeMint),
            escrow: pda.escrowPda(k.market),
            escrowOutcome: a.side === "yes" ? pda.escrowYesPda(k.market) : pda.escrowNoPda(k.market),
            collateralProgram: k.collateralProgram,
            outcomeProgram: TOKEN_2022_PROGRAM,
            associatedTokenProgram: ATA_PROGRAM,
            systemProgram: SYSTEM_PROGRAM,
          })
          .instruction();
        return [[ix]];
      }
      case "sets": {
        const k = marketKeys(a.market);
        const owner = new PublicKey(a.owner);
        const ix = await methods
          .sets(new BN(a.amount.toString()), a.mint)
          .accountsStrict({
            owner,
            market: k.market,
            collateralMint: k.collateralMint,
            yesMint: k.yesMint,
            noMint: k.noMint,
            vault: pda.vaultPda(k.market),
            ownerCollateral: k.collateralAta(owner),
            ownerYes: pda.outcomeAta(owner, k.yesMint),
            ownerNo: pda.outcomeAta(owner, k.noMint),
            collateralProgram: k.collateralProgram,
            outcomeProgram: TOKEN_2022_PROGRAM,
            associatedTokenProgram: ATA_PROGRAM,
            systemProgram: SYSTEM_PROGRAM,
          })
          .instruction();
        return [[ix]];
      }
      case "observe": {
        if (a.market.rule_kind === "web_proof") throw new Error("Web-proof evidence is posted with the CLI or a keeper: predicant prove <market>.");        const market = new PublicKey(a.market.address);
        const observer = new PublicKey(a.observer);
        if (a.market.rule_kind === "pyth_price") {
          const feed = a.market.rule.feed_account ?? feedById(String(a.market.rule.feed_id))?.account;
          if (!feed) throw new Error("This market's Pyth feed has no known price account.");
          const priceUpdate = new PublicKey(String(feed));
          const [info, rd, slot] = await Promise.all([this.connection.getAccountInfo(priceUpdate), this.priceReadings(a.market), this.connection.getSlot("confirmed")]);
          const u = info ? parsePriceUpdate(info.data) : null;
          if (!u) throw new Error("Couldn't read the feed's Pyth price account.");
          const due = postableSlots(a.market, rd, u.publishTime, u.prevPublishTime, Math.floor(Date.now() / 1000), slot);
          if (!due.length) throw new Error("Pyth's latest update can't be posted now: each reading is the first update at or after close, +30 s or +60 s. Try again in a few seconds.");
          const ixs = await Promise.all(
            due.map((i) =>
              methods
                .observePyth(i)
                .accountsStrict({ observer, market, readings: pda.priceReadingsPda(market), priceUpdate, systemProgram: SYSTEM_PROGRAM })
                .instruction(),
            ),
          );
          return [ixs];
        }
        const target = new PublicKey(String(a.market.rule_kind === "token_supply" ? a.market.rule.mint : a.market.rule.account));
        // The program checks the transaction holds only compute-budget instructions and this one.
        const ix = await methods.observeAccount().accountsStrict({ observer, market, target, instructions: SYSVAR_INSTRUCTIONS_PUBKEY }).instruction();
        return [[ix]];
      }
      case "settle": {
        const k = marketKeys(a.market);
        const settler = new PublicKey(a.settler);
        // Who earns the keeper bounty: whoever posted the deciding reading or
        // evidence (on a web-proof market, the challenger when a challenge made
        // it INVALID); the settler when it settles INVALID for lack of one, or
        // because too few sources showed the claim in time (resolve::settle).
        let bountyOwner = a.market.observation ? new PublicKey(a.market.observation.by) : settler;
        let webRecord: PublicKey | null = null;
        let priceReadings: PublicKey | null = null;
        if (a.market.rule_kind === "pyth_price" && a.market.observation) {
          // Price markets settle on the median reading; its poster earns the bounty.
          priceReadings = pda.priceReadingsPda(k.market);
          const rd = a.market.price_readings ?? (await this.priceReadings(a.market));
          const med = rd?.median_index;
          bountyOwner = rd && med !== null && med !== undefined && rd.readings[med].by ? new PublicKey(rd.readings[med].by!) : settler;
        }
        if (a.market.rule_kind === "web_proof" && a.market.observation) {
          webRecord = pda.webProofPda(k.market);
          const e = a.market.evidence ?? (await this.evidence(a.market));
          if (!e) throw new Error("This market's evidence record is missing.");
          bountyOwner = e.challenged && e.challenger ? new PublicKey(e.challenger) : e.complete === false ? settler : new PublicKey(e.posted_by);
        }
        const ix = await methods
          .settle()
          .accountsStrict({
            settler,
            market: k.market,
            collateralMint: k.collateralMint,
            escrow: pda.escrowPda(k.market),
            bountyTo: k.collateralAta(bountyOwner),
            collateralProgram: k.collateralProgram,
            webRecord,
            priceReadings,
          })
          .instruction();
        return [[ensureAta(settler, bountyOwner, k.collateralMint, k.collateralProgram), ix]];
      }
      case "redeem":
      case "redeem_many": {
        const owner = new PublicKey(a.owner);
        const redeemIx = (it: { market: MarketView; yes: bigint; no: bigint }) => {
          const k = marketKeys(it.market);
          return methods
            .redeem(new BN(it.yes.toString()), new BN(it.no.toString()))
            .accountsStrict({
              owner,
              market: k.market,
              collateralMint: k.collateralMint,
              yesMint: k.yesMint,
              noMint: k.noMint,
              vault: pda.vaultPda(k.market),
              ownerCollateral: k.collateralAta(owner),
              ownerYes: it.yes > 0n ? pda.outcomeAta(owner, k.yesMint) : null,
              ownerNo: it.no > 0n ? pda.outcomeAta(owner, k.noMint) : null,
              collateralProgram: k.collateralProgram,
              outcomeProgram: TOKEN_2022_PROGRAM,
            })
            .instruction();
        };
        const items = a.type === "redeem" ? [a] : a.items;
        const groups: TransactionInstruction[][] = [];
        for (let i = 0; i < items.length; i += REDEEM_PER_TX) {
          const chunk = items.slice(i, i + REDEEM_PER_TX);
          // The cash account for every market's payout (idempotent; markets on one cash token share it).
          const atas = new Map<string, TransactionInstruction>();
          for (const it of chunk) {
            const k = marketKeys(it.market);
            atas.set(k.collateralMint.toBase58(), ensureAta(owner, owner, k.collateralMint, k.collateralProgram));
          }
          groups.push([...atas.values(), ...(await Promise.all(chunk.map(redeemIx)))]);
        }
        return groups;
      }
      case "create": {
        const creator = new PublicKey(a.creator);
        const collateralMint = new PublicKey(a.collateralMint);
        const mintInfo = await this.connection.getAccountInfo(collateralMint);
        if (mintInfo && !mintInfo.owner.equals(TOKEN_PROGRAM)) throw new Error("The collateral must be a classic SPL Token mint.");
        const collateralProgram = TOKEN_PROGRAM;
        const id = eventId(a.spec);
        const market = pda.marketPda(id, creator);
        const yesMint = pda.yesMintPda(market);
        const noMint = pda.noMintPda(market);
        const r = a.spec.rule;
        const { spec, params } = createMarketArgs(a.spec, a.params);
        // Web-proof markets list their witnesses' accounts (writable): each takes on the market's obligations.
        const witnessAccounts = r.kind === "web_proof" ? r.witnesses.map((w) => ({ pubkey: pda.witnessPda(w), isSigner: false, isWritable: true })) : [];
        const create = await methods
          .createMarket(Array.from(id), spec, params)
          .accountsStrict({
            creator,
            market,
            collateralMint,
            yesMint,
            noMint,
            collateralProgram,
            outcomeProgram: TOKEN_2022_PROGRAM,
            systemProgram: SYSTEM_PROGRAM,
          })
          .remainingAccounts(witnessAccounts)
          .instruction();
        const open = await this.openIx(creator, market, collateralMint, collateralProgram, r.kind === "web_proof" ? r.witnesses : undefined);
        const budget = ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 });
        // Tags ride with create_market (atomically) when they fit, else right after it.
        const tag = a.tags?.length
          ? await methods
              .tagMarket(a.tags)
              .accountsStrict({ payer: creator, creator, market, tags: marketTagsPda(market), systemProgram: SYSTEM_PROGRAM })
              .instruction()
          : null;
        // An early end of trading is set before the market opens, with create_market.
        const tradingEnd = a.tradingEndTs
          ? await methods.setTradingEnd(new BN(a.tradingEndTs)).accountsStrict({ creator, market }).instruction()
          : null;
        const fits = (ixs: TransactionInstruction[]) => {
          const probe = new Transaction({ feePayer: creator, blockhash: PublicKey.default.toBase58(), lastValidBlockHeight: 0 }).add(...ixs);
          // web3.js throws (rather than returning a size) once a transaction passes the limit.
          try {
            return probe.serialize({ requireAllSignatures: false, verifySignatures: false }).length <= TX_LIMIT;
          } catch {
            return false;
          }
        };
        const base = tradingEnd ? [budget, create, tradingEnd] : [budget, create];
        const first = tag && fits([...base, tag]) ? [...base, tag] : base;
        const tagAlone = tag && first.length === base.length ? [[tag]] : [];
        // A price market opens only after its witnesses' checks: create it alone.
        if (r.kind === "pyth_price") return [first, ...tagAlone];
        // The program re-checks this hash; a mismatch here would mean our borsh differs from the program's.
        if (encodeEventSpec(a.spec).length === 0) throw new Error("empty event spec");
        // One transaction when it fits the legacy size limit, otherwise two (or three).
        if (!tagAlone.length && fits([...first, open])) return [[...first, open]];
        return [first, ...tagAlone, [open]];
      }
      case "open": {
        const m = a.market;
        if (m.opened) throw new Error("This market is already open.");
        const creator = new PublicKey(a.creator);
        if (m.creator !== a.creator) throw new Error("Only the market's creator can open it.");
        const webWitnesses = m.rule_kind === "web_proof" ? (m.rule as { witnesses?: string[] }).witnesses : undefined;
        const ix = await this.openIx(creator, new PublicKey(m.address), new PublicKey(m.collateral_mint), new PublicKey(m.collateral_program ?? TOKEN_PROGRAM), webWitnesses);
        return [[ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }), ix]];
      }
      case "check_volume":
      case "open_price": {
        const m = a.market;
        if (m.rule_kind !== "pyth_price") throw new Error("Only price markets have opening checks.");
        if (m.opened) throw new Error("This market is already open.");
        const rule = m.rule as unknown as { mint: string; witnesses: string[]; threshold: number; expo: number; max_conf_bps: number; feed_account?: string; feed_id: string };
        const registry = await this.witnesses();
        const submitter = new PublicKey(a.submitter);
        const market = new PublicKey(m.address);
        const sightingsOf = (rs: PriceReading[]) =>
          rs.map((x) => ({
            fetchedAt: new BN(x.fetchedAt),
            httpStatus: x.httpStatus,
            contentSha256: Array.from(hexToBytes(x.contentSha256)),
            extracted: x.extracted,
            signature: Array.from(hexToBytes(x.signature)),
          }));
        const signers = (rs: PriceReading[]) => rs.map((x) => ({ pubkey: pda.witnessPda(x.witness), isSigner: false, isWritable: true }));
        const budget = ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 });
        // Either fixed source is enough (instructions/price.rs): CoinGecko first, then GeckoTerminal.
        const answers: string[] = [];
        if (a.type === "check_volume") {
          for (let src = 0; src < PRICE_SOURCES; src++) {
            const url = marketDataUrl(rule.mint, src);
            const g = await gather(rule.witnesses, registry, url, volumeCheck(rule.mint, src));
            const picked = volumeEvidence(g.readings, rule.threshold, await this.chainTime());
            if (!picked) {
              answers.push(`${PRICE_SOURCE_NAMES[src]}: ${gatheredLines(g) || "nothing"}`);
              continue;
            }
            this.lastExtra = { readings: g.readings, errors: g.errors, source: url, source_index: src };
            const ix = await methods.checkVolume(src, sightingsOf(picked)).accountsStrict({ submitter, market }).remainingAccounts(signers(picked)).instruction();
            return [[budget, ix]];
          }
          throw new Error(
            `The volume check needs ${rule.threshold} witnesses on one source showing at least $${MIN_DAILY_VOLUME_USD.toLocaleString("en-US")} of daily volume. They answered: ${answers.join(" / ")}.`,
          );
        }
        const account = rule.feed_account ?? feedById(rule.feed_id)?.account;
        if (!account) throw new Error("This market's Pyth feed has no known price account.");
        const info = await this.connection.getAccountInfo(new PublicKey(account), "confirmed");
        const pyth = info ? parsePriceUpdate(info.data) : null;
        if (!pyth) throw new Error("Couldn't read the feed's Pyth price account.");
        const now = await this.chainTime();
        if (now - pyth.publishTime > OPEN_PRICE_MAX_AGE_SECS - 10)
          throw new Error(`Pyth's price was last updated ${now - pyth.publishTime} seconds ago; the opening price must be at most ${OPEN_PRICE_MAX_AGE_SECS} seconds old. Try again in a moment.`);
        if (pyth.price <= 0n || pyth.conf * 10_000n > BigInt(rule.max_conf_bps) * pyth.price) throw new Error("Pyth's confidence interval is wider than this market accepts right now. Try again in a moment.");
        for (let src = 0; src < PRICE_SOURCES; src++) {
          const url = marketDataUrl(rule.mint, src);
          const g = await gather(rule.witnesses, registry, url, priceCheck(rule.mint, src));
          const picked = priceEvidence(g.readings, rule.threshold, rule.expo, pyth.price, pyth.publishTime);
          if (!picked) {
            answers.push(`${PRICE_SOURCE_NAMES[src]}: ${gatheredLines(g) || "nothing"}`);
            continue;
          }
          this.lastExtra = {
            readings: g.readings,
            errors: g.errors,
            source: url,
            source_index: src,
            pyth_price: pyth.price.toString(),
            pyth_price_display: fmtScaled(pyth.price, pyth.expo),
            pyth_publish_time: pyth.publishTime,
          };
          const ix = await methods
            .recordOpenPrice(src, sightingsOf(picked))
            .accountsStrict({ submitter, market, priceUpdate: new PublicKey(account) })
            .remainingAccounts(signers(picked))
            .instruction();
          return [[budget, ix]];
        }
        throw new Error(
          `The opening price needs ${rule.threshold} witnesses on one source whose price is within ${MAX_PRICE_GAP_BPS / 100}% of Pyth's ${fmtScaled(pyth.price, pyth.expo)}. They answered: ${answers.join(" / ")}.`,
        );
      }
    }
  }

  /** Extra output of the last instructions() call (the witnesses' readings), handed to build(). */
  private lastExtra: Record<string, unknown> | null = null;

  /** The chain's clock (unix seconds), which the program checks freshness against. */
  async chainTime(): Promise<number> {
    const clock = await this.connection.getAccountInfo(new PublicKey("SysvarC1ock11111111111111111111111111111111"), "confirmed");
    if (!clock) return Math.floor(Date.now() / 1000);
    return Number(Buffer.from(clock.data).readBigInt64LE(32));
  }

  /**
   * open_market. A web-proof market also passes the SOL/USD price account and
   * its listed witnesses (read-only, in order): the program caps its money at
   * 20× the stake of its cheapest quorum (program: stake_cap).
   */
  private async openIx(
    creator: PublicKey,
    market: PublicKey,
    collateralMint: PublicKey,
    collateralProgram: PublicKey,
    webWitnesses?: string[],
  ): Promise<TransactionInstruction> {
    const methods = this.program.methods as Decoded;
    const stakeAccounts = webWitnesses
      ? [
          { pubkey: new PublicKey(SOL_USD_ACCOUNT), isSigner: false, isWritable: false },
          ...webWitnesses.map((w) => ({ pubkey: pda.witnessPda(w), isSigner: false, isWritable: false })),
        ]
      : [];
    return methods
      .openMarket()
      .accountsStrict({
        creator,
        market,
        collateralMint,
        yesMint: pda.yesMintPda(market),
        noMint: pda.noMintPda(market),
        vault: pda.vaultPda(market),
        feeVault: pda.feeVaultPda(market),
        escrow: pda.escrowPda(market),
        escrowYes: pda.escrowYesPda(market),
        escrowNo: pda.escrowNoPda(market),
        creatorCollateral: pda.ata(creator, collateralMint, collateralProgram),
        collateralProgram,
        outcomeProgram: TOKEN_2022_PROGRAM,
        systemProgram: SYSTEM_PROGRAM,
      })
      .remainingAccounts(stakeAccounts)
      .instruction();
  }
}

/** Number of CMP variants, exported for the create wizard's select. */
export const CMPS = CMP_BY_INDEX;

/** What history needs of a transaction: its logs, slot and time. */
export interface TxLogs {
  slot: number;
  blockTime: number | null;
  meta: { logMessages: string[] } | null;
}

/**
 * The logs of `signatures`, in order (null for any the RPC can't give), in one
 * batched JSON-RPC request. web3.js's getTransactions parses whole transactions
 * and can't read version 1 ones (on devnet now): one in a market's history made
 * the whole call fail. Only the logs are needed, so they're asked for directly.
 */
export async function transactionLogs(endpoint: string, signatures: string[], fetchFn: typeof fetch = fetch): Promise<(TxLogs | null)[]> {
  if (!signatures.length) return [];
  const body = signatures.map((sig, id) => ({
    jsonrpc: "2.0",
    id,
    method: "getTransaction",
    params: [sig, { encoding: "json", commitment: "confirmed", maxSupportedTransactionVersion: 1 }],
  }));
  const res = await fetchFn(endpoint, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  if (!res.ok) throw new Error(`RPC answered ${res.status}`);
  const answers = (await res.json()) as Array<{ id: number; result?: { slot: number; blockTime: number | null; meta: { logMessages?: string[] } | null } | null }>;
  const out: (TxLogs | null)[] = signatures.map(() => null);
  for (const a of Array.isArray(answers) ? answers : []) {
    const r = a?.result;
    if (r && typeof a.id === "number" && a.id < out.length) out[a.id] = { slot: r.slot, blockTime: r.blockTime ?? null, meta: r.meta ? { logMessages: r.meta.logMessages ?? [] } : null };
  }
  return out;
}
