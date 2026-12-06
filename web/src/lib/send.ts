/**
 * Sign, send and time transactions. The finality timer shows times measured
 * here from the moment the signed transaction is handed over (to the gateway's
 * relay or the RPC): when it is first reported processed, confirmed
 * (supermajority vote) and finalized. Nothing is estimated or made up; in demo
 * mode the timer says the numbers are simulated.
 *
 * With a gateway up, the blockhash, the send and the status polling go through
 * its relay (relay.ts), which spares the browser the public RPC's rate limits.
 * The RPC is used directly when the relay is missing (an older gateway) or
 * unreachable, and for a transaction the relay declines to carry (422). A
 * refusal (400) or the RPC's rejection through the relay (502) is shown as is,
 * never retried elsewhere.
 */
import { ComputeBudgetProgram, Connection, PublicKey, SendTransactionError, Transaction, TransactionInstruction, VersionedTransaction } from "@solana/web3.js";
import idl from "../idl/predicant.json";
import { CASH } from "./cash";
import { Relay, RelayError, RelayStatus } from "./relay";
import { reportClientError, TelemetryAction } from "./telemetry";

export interface Signer {
  publicKey: { toBase58(): string };
  signTransaction(tx: Transaction): Promise<Transaction>;
  signAllTransactions?(txs: Transaction[]): Promise<Transaction[]>;
}

export interface TxTiming {
  signature: string;
  sentAt: number;
  processedMs?: number;
  confirmedMs?: number;
  finalizedMs?: number;
  error?: string;
}

export interface SendProgress {
  phase: "signing" | "sending" | "confirming" | "done" | "error";
  index: number;
  total: number;
  timings: TxTiming[];
  simulated?: boolean;
  error?: string;
}

const now = () => performance.now();

/** The relay every send uses unless told otherwise; the data provider sets it while the gateway is the source. */
let defaultRelay: Relay | null = null;
export function setDefaultRelay(r: Relay | null): void {
  defaultRelay = r;
}

type Statuses = (signatures: string[]) => Promise<Array<RelayStatus | null> | null>;

const BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
function base58(bytes: Uint8Array): string {
  let n = 0n;
  for (const b of bytes) n = n * 256n + BigInt(b);
  let s = "";
  while (n > 0n) {
    s = BASE58[Number(n % 58n)] + s;
    n /= 58n;
  }
  for (const b of bytes) {
    if (b !== 0) break;
    s = "1" + s;
  }
  return s;
}

/**
 * Where a send goes: the relay while it answers, the RPC otherwise. One per
 * signAndSend call; `via` records the last route used (for tests and logs).
 */
export class Route {
  via: "relay" | "rpc" = "rpc";

  constructor(
    readonly connection: Connection,
    private readonly relay: Relay | null,
  ) {}

  private get relayOn(): boolean {
    return !!this.relay && this.relay.available();
  }

  async blockhash(): Promise<{ blockhash: string; lastValidBlockHeight: number }> {
    if (this.relayOn) {
      try {
        const r = await this.relay!.blockhash();
        this.via = "relay";
        return r;
      } catch (e) {
        if (!(e instanceof RelayError) || !e.fallsBack) throw e;
      }
    }
    this.via = "rpc";
    return this.connection.getLatestBlockhash("confirmed");
  }

  /** Send a signed transaction; a RelayError "refused" or "rejected" comes back as is. */
  async send(tx: Transaction): Promise<string> {
    const wire = tx.serialize();
    let relayLost = false;
    if (this.relayOn) {
      try {
        const sig = await this.relay!.send(wire);
        this.via = "relay";
        return sig;
      } catch (e) {
        if (!(e instanceof RelayError) || !e.fallsBack) throw e;
        relayLost = e.kind === "unreachable";
      }
    }
    this.via = "rpc";
    try {
      return await this.connection.sendRawTransaction(wire, { skipPreflight: false, preflightCommitment: "processed", maxRetries: 5 });
    } catch (err) {
      // The relay may have passed it on before it stopped answering: then the same
      // signed transaction is already on its way, and the direct send's refusal is moot.
      const first = tx.signatures[0]?.signature;
      if (relayLost && first) {
        const sig = base58(first);
        const st = await this.connection.getSignatureStatuses([sig]).catch(() => null);
        if (st?.value[0]) return sig;
      }
      throw err;
    }
  }

  /**
   * Send the same signed transaction again while it hasn't been confirmed (the
   * RPC drops transactions it can't place, and the relay's RPC doesn't retry).
   * "sent": it went out, or it had already landed; "expired": its blockhash is
   * gone, so it can never land; "stop": the network refused it for another
   * reason, so further copies are pointless.
   */
  async resend(tx: Transaction): Promise<ResendResult> {
    const wire = tx.serialize();
    const said = (e: unknown): ResendResult => {
      const text = e instanceof Error ? e.message : String(e);
      if (/already been processed|AlreadyProcessed/i.test(text)) return "sent";
      if (/Blockhash not found|block height exceeded|BlockhashNotFound/i.test(text)) return "expired";
      return "stop";
    };
    if (this.relayOn) {
      try {
        await this.relay!.send(wire);
        return "sent";
      } catch (e) {
        if (!(e instanceof RelayError) || !e.fallsBack) return said(e);
      }
    }
    try {
      await this.connection.sendRawTransaction(wire, { skipPreflight: false, preflightCommitment: "confirmed", maxRetries: 0 });
      return "sent";
    } catch (e) {
      // A 429 or a dropped connection says nothing about the transaction: try again next time.
      const text = e instanceof Error ? e.message : String(e);
      return /429|Too Many|fetch failed|Failed to fetch|NetworkError/i.test(text) ? "sent" : said(e);
    }
  }

  /** Statuses, or null when neither route answered this time (the caller polls again). */
  statuses: Statuses = async (signatures) => {
    if (this.relayOn) {
      try {
        return await this.relay!.statuses(signatures);
      } catch {
        /* this poll goes to the RPC */
      }
    }
    const res = await this.connection.getSignatureStatuses(signatures).catch(() => null);
    return res ? res.value.map((s) => (s ? { slot: s.slot, confirmations: s.confirmations, err: s.err, confirmationStatus: s.confirmationStatus ?? null } : null)) : null;
  };
}

export type ResendResult = "sent" | "expired" | "stop";

/**
 * Status polling: the first wait, the longest, and the growth between them
 * (400 ms, 600 ms, 900 ms … up to 2 s). Every poll is one getSignatureStatuses
 * on the gateway's paid RPC (or the public one), so it slows down quickly.
 */
export const POLL_MS = { fast: 400, slow: 2_000 };
const POLL_GROWTH = 1.5;
/** How often an unconfirmed transaction is sent again. */
export const RESEND_MS = 2_500;
/** The longest a transaction is tracked (a blockhash lives about 60 to 90 s). */
export const TRACK_MS = 90_000;
/** The transaction can no longer land: its blockhash expired before any copy was processed. */
export const NOT_LANDED = "The transaction didn't land before it expired, so nothing was charged. Please try again.";

/**
 * Poll a signature's status until finalized (or timeout), more slowly as it
 * goes (`pollMs.fast` rising to `pollMs.slow`). Calls onUpdate on every new
 * stage. With `resend`, the same signed transaction goes out again every
 * `resendMs` until it is confirmed; once its blockhash has expired with no
 * copy processed, it fails with NOT_LANDED (nothing was charged).
 */
export async function trackSignature(
  statuses: Statuses,
  t: TxTiming,
  onUpdate: () => void,
  opts: { untilFinalized: boolean; timeoutMs?: number; pollMs?: { fast: number; slow: number }; resend?: () => Promise<ResendResult>; resendMs?: number } = { untilFinalized: true },
): Promise<void> {
  const deadline = t.sentAt + (opts.timeoutMs ?? TRACK_MS);
  const poll = opts.pollMs ?? POLL_MS;
  const resendMs = opts.resendMs ?? RESEND_MS;
  let wait = poll.fast;
  let resending = !!opts.resend;
  let nextResend = t.sentAt + resendMs;
  let nextPoll = now();
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, Math.max(0, ms)));
  while (now() < deadline) {
    // Re-sends keep their own clock (every resendMs while unconfirmed), polls theirs.
    if (resending && t.confirmedMs === undefined && now() >= nextResend) {
      const r = await opts.resend!().catch((): ResendResult => "sent");
      nextResend = now() + resendMs;
      if (r === "stop") resending = false;
      if (r === "expired") {
        resending = false;
        // One last look: a copy may have been processed just before the blockhash went.
        if (!(await statuses([t.signature]).catch(() => null))?.[0]) {
          t.error = NOT_LANDED;
          onUpdate();
          return;
        }
        nextPoll = now();
      }
    }
    if (now() < nextPoll) {
      await sleep(Math.min(nextPoll, resending && t.confirmedMs === undefined ? nextResend : Infinity) - now());
      continue;
    }
    const res = await statuses([t.signature]).catch(() => null);
    const st = res?.[0];
    const elapsed = now() - t.sentAt;
    nextPoll = now() + wait;
    wait = Math.min(poll.slow, Math.ceil(wait * POLL_GROWTH));
    if (st?.err) {
      t.error = JSON.stringify(st.err);
      onUpdate();
      return;
    }
    if (st) {
      const level = st.confirmationStatus;
      let changed = false;
      if (t.processedMs === undefined) {
        t.processedMs = elapsed;
        changed = true;
      }
      if ((level === "confirmed" || level === "finalized") && t.confirmedMs === undefined) {
        t.confirmedMs = elapsed;
        changed = true;
      }
      if (level === "finalized" && t.finalizedMs === undefined) {
        t.finalizedMs = elapsed;
        changed = true;
      }
      if (changed) onUpdate();
      if (t.finalizedMs !== undefined || (!opts.untilFinalized && t.confirmedMs !== undefined)) return;
    }
  }
  if (t.confirmedMs === undefined) t.error = "Not confirmed in time. It may still land; check the explorer.";
  onUpdate();
}

/**
 * Room over the compute simulation measured, and the most a transaction may ask
 * for. Generous on purpose: a wallet can add its own instructions before signing
 * (Phantom adds guard checks), and with no priority fee a higher limit costs nothing.
 * No loaded-account-data limit: one measured on our transaction failed once Phantom
 * added instructions that load another program ("exceeded max loaded accounts data size cap").
 */
const UNITS_HEADROOM = 1.5;
const UNITS_EXTRA = 50_000;
const MAX_UNITS = 1_400_000;
/**
 * The loaded-account-data limit: set explicitly (Phantom's guidance; a wallet may
 * otherwise set its own), with room for programs a wallet's added instructions
 * load. A limit of exactly what simulation measured failed once Phantom added its
 * guard checks ("exceeded max loaded accounts data size cap").
 */
const DATA_EXTRA = 8 * 1024 * 1024;
const MAX_LOADED_DATA = 64 * 1024 * 1024;

/**
 * Programs whose cost simulation may not show in units consumed: signature
 * precompiles (a passkey's Secp256r1, Ed25519, Secp256k1) and the Swig smart
 * wallet that passkey transactions go through (AgentBudget.tsx sets their limit
 * on purpose). A transaction calling one keeps the limit it was built with.
 */
const KEEP_LIMIT_PROGRAMS = [
  "Secp256r1SigVerify1111111111111111111111111",
  "Ed25519SigVerify111111111111111111111111111",
  "KeccakSecp256k11111111111111111111111111111",
  "swigypWHEksbC64pWKwah1WTeh9JXwx8H1rJHLdbQMB",
].map((k) => new PublicKey(k));

/**
 * Lower a transaction's own SetComputeUnitLimit to `units` (what simulation
 * measured, with room), never raise it. Wallets such as Phantom set their
 * priority fee in proportion to the limit: a fixed 1,000,000 on a ~60,000-unit
 * order made it cost about 76 times the base fee. Left alone: a transaction
 * with more than one limit, or one calling a program in KEEP_LIMIT_PROGRAMS.
 */
export function lowerUnitLimit(tx: Transaction, units: number): boolean {
  if (tx.instructions.some((ix) => KEEP_LIMIT_PROGRAMS.some((p) => ix.programId.equals(p)))) return false;
  const at = tx.instructions.flatMap((ix, i) => (ix.programId.equals(ComputeBudgetProgram.programId) && ix.data[0] === 2 && ix.data.length === 5 ? [i] : []));
  if (at.length !== 1) return false;
  const current = tx.instructions[at[0]].data.readUInt32LE(1);
  if (units >= current) return false;
  const instructions = [...tx.instructions];
  instructions[at[0]] = ComputeBudgetProgram.setComputeUnitLimit({ units });
  tx.instructions = instructions;
  return true;
}

/**
 * Simulate `tx` (signatures not checked) before the wallet sees it, and when it
 * carries no compute-budget instruction of its own, add explicit compute-unit
 * and loaded-account-data limits from what the simulation measured. Wallets
 * (Phantom) warn when they can't predict a transaction; their guidance is to
 * simulate first and set these limits explicitly. A transaction that already
 * has a compute-unit limit gets it lowered to the same measured size (never
 * raised; see lowerUnitLimit). Returns whether it simulated cleanly; false also
 * when the RPC couldn't simulate at all (nothing changes then).
 */
export async function prepareForWallet(
  connection: Connection,
  tx: Transaction,
  /** Called when the simulation ran and said the transaction would fail (not when the RPC couldn't simulate). */
  onFail?: (err: unknown, logs: string[]) => void,
): Promise<boolean> {
  if (typeof connection.simulateTransaction !== "function" || !tx.feePayer || !tx.recentBlockhash) return false;
  try {
    const sim = await connection.simulateTransaction(new VersionedTransaction(tx.compileMessage()), {
      sigVerify: false,
      replaceRecentBlockhash: true,
      commitment: "confirmed",
    });
    const v = sim.value as { err: unknown; logs?: string[] | null; unitsConsumed?: number; loadedAccountsDataSize?: number };
    if (v.err) {
      try {
        onFail?.(v.err, v.logs ?? []);
      } catch {
        /* a report never changes the outcome */
      }
      return false;
    }
    const hasBudget = tx.instructions.some((ix) => ix.programId.equals(ComputeBudgetProgram.programId));
    const units = v.unitsConsumed ? Math.min(MAX_UNITS, Math.ceil(v.unitsConsumed * UNITS_HEADROOM) + UNITS_EXTRA) : 0;
    if (hasBudget && units) lowerUnitLimit(tx, units);
    if (!hasBudget && units) {
      const limits = [ComputeBudgetProgram.setComputeUnitLimit({ units })];
      if (v.loadedAccountsDataSize) {
        // SetLoadedAccountsDataSizeLimit (tag 4, u32 bytes); web3.js has no helper for it.
        const data = Buffer.alloc(5);
        data[0] = 4;
        data.writeUInt32LE(Math.min(MAX_LOADED_DATA, v.loadedAccountsDataSize + DATA_EXTRA), 1);
        limits.push(new TransactionInstruction({ programId: ComputeBudgetProgram.programId, keys: [], data }));
      }
      tx.instructions = [...limits, ...tx.instructions];
    }
    return true;
  } catch {
    return false;
  }
}

/** A failed simulation as one sentence: the program's error by its IDL name and message when there is one. */
function simulationFailure(f: { err: unknown; logs: string[] }): string {
  const text = `${typeof f.err === "string" ? f.err : JSON.stringify(f.err)}\n${f.logs.join("\n")}`;
  return friendlyErrorText(text);
}

/** A send failure as one sentence: the relay's refusal as it said it, anything else through friendlyError. */
async function sendFailure(err: unknown, connection: Connection): Promise<string> {
  if (err instanceof RelayError && err.kind === "refused") return `The gateway wouldn't send it: ${err.message.replace(/\.$/, "")}.`;
  return friendlyError(err, connection);
}

/**
 * Sign every transaction (one wallet prompt when the wallet supports it, and
 * when each simulates on its own), then send them in order, each confirmed
 * before the next. When a later one only works after an earlier one has landed
 * (it doesn't simulate yet), each is signed just before it's sent, so the
 * wallet simulates it against the chain as it is then. The last one keeps
 * being tracked to finalized in the background. `relay` overrides the default
 * (null: straight to the RPC). `telemetry` names the action in the browser error
 * report a failure sends to the gateway (telemetry.ts: only while a gateway is
 * the data source, never awaited).
 */
export async function signAndSend(
  connection: Connection,
  wallet: Signer,
  txs: Transaction[],
  onProgress: (p: SendProgress) => void,
  opts: { relay?: Relay | null; pollMs?: { fast: number; slow: number }; resendMs?: number; telemetry?: TelemetryAction } = {},
): Promise<TxTiming[]> {
  const route = new Route(connection, opts.relay !== undefined ? opts.relay : defaultRelay);
  const timings: TxTiming[] = [];
  const report = (phase: SendProgress["phase"], index: number, error?: string) =>
    onProgress({ phase, index, total: txs.length, timings: timings.map((t) => ({ ...t })), error });
  const action = opts.telemetry ?? "other";
  const failed = (phase: "sign" | "send" | "confirm", error: unknown) => reportClientError({ action, phase, error });
  const simFailed = (err: unknown, logs: string[]) => reportClientError({ action, phase: "simulate", error: `Simulation failed: ${JSON.stringify(err)}`, logs });
  /** Run a step; a failure is reported under `phase` and thrown on unchanged. */
  const step = async <T,>(phase: "sign" | "send", fn: () => Promise<T>): Promise<T> => {
    try {
      return await fn();
    } catch (err) {
      failed(phase, err);
      throw err;
    }
  };

  report("signing", 0);
  // Fresh blockhash for anything built earlier than a few seconds ago.
  const { blockhash, lastValidBlockHeight } = await step("send", () => route.blockhash());
  for (const tx of txs) {
    tx.recentBlockhash = blockhash;
    tx.lastValidBlockHeight = lastValidBlockHeight;
    if (!tx.feePayer) throw new Error("Transaction has no fee payer.");
  }
  // A later transaction may fail its first simulation only because an earlier one has to
  // land first: only the first one's failure is reported here, the others' when re-simulated.
  let firstFailed: { err: unknown; logs: string[] } | null = null;
  const onFirstFail = (err: unknown, logs: string[]) => {
    firstFailed = { err, logs };
    simFailed(err, logs);
  };
  const simulated = await Promise.all(txs.map((tx, i) => prepareForWallet(connection, tx, i === 0 ? onFirstFail : undefined)));
  // The first transaction depends on nothing sent here: when simulation says it fails, it
  // will fail on chain too. Say why now instead of opening the wallet. (Only when the RPC
  // couldn't simulate at all does it go on to the wallet unchecked.)
  if (firstFailed) {
    const msg = simulationFailure(firstFailed);
    report("error", 0, msg);
    throw new Error(msg);
  }
  const together = txs.length > 1 && !!wallet.signAllTransactions && simulated.every(Boolean);
  const signed = together ? await step("sign", () => wallet.signAllTransactions!(txs)) : [];
  for (let i = 0; i < txs.length; i++) {
    // Signed one at a time: one that didn't simulate before may now that the earlier ones landed.
    if (!signed[i] && i > 0 && !simulated[i]) await prepareForWallet(connection, txs[i], simFailed);
    const tx = signed[i] ?? (await step("sign", () => wallet.signTransaction(txs[i])));
    report("sending", i);
    let signature: string;
    const sentAt = now();
    try {
      signature = await route.send(tx);
    } catch (err) {
      failed("send", err);
      const msg = await sendFailure(err, connection);
      report("error", i, msg);
      throw new Error(msg);
    }
    const t: TxTiming = { signature, sentAt };
    timings.push(t);
    report("confirming", i);
    const last = i === txs.length - 1;
    const tracking = trackSignature(route.statuses, t, () => report(t.error ? "error" : t.finalizedMs !== undefined && last ? "done" : "confirming", i, t.error), {
      untilFinalized: true,
      pollMs: opts.pollMs,
      // The same signed transaction again every few seconds until it is confirmed.
      resend: () => route.resend(tx),
      resendMs: opts.resendMs,
    });
    // Wait for confirmation before the next transaction; keep tracking the last one to finalized.
    while (t.confirmedMs === undefined && !t.error) await new Promise((r) => setTimeout(r, 50));
    if (t.error) {
      await tracking;
      failed("confirm", t.error);
      throw new Error(await friendlyError(t.error, connection));
    }
    if (!last) await tracking.catch(() => undefined);
  }
  return timings;
}

const ERRORS = new Map<number, string>(
  ((idl as { errors?: Array<{ code: number; msg?: string; name: string }> }).errors ?? []).map((e) => [e.code, e.msg ?? e.name]),
);

/** Turn an RPC or program error into one plain sentence. */
export async function friendlyError(err: unknown, connection?: Connection): Promise<string> {
  let logs: string[] = [];
  if (err instanceof SendTransactionError && connection) {
    logs = (await err.getLogs(connection).catch(() => [])) ?? [];
  }
  return friendlyErrorText(`${err instanceof Error ? err.message : String(err)}\n${logs.join("\n")}`);
}

/** How `friendlyErrorText` begins when a token account (pUSDC) is short. */
export const NOT_ENOUGH_CASH = `Not enough ${CASH} in your wallet for this.`;
/** ...when it can't tell whether SOL or a token account is short. */
export const NOT_ENOUGH_BALANCE = "Not enough balance for this.";
/** ...when SOL is short. */
export const NOT_ENOUGH_SOL = "Not enough devnet SOL for this. Get some on the Faucet page first.";

/** An error's text (with any program logs) as one plain sentence. */
export function friendlyErrorText(text: string): string {
  const anchorMsg = /Error Message: ([^\n.]+)/.exec(text);
  if (anchorMsg) return `${anchorMsg[1]}.`;
  const custom = /custom program error: 0x([0-9a-f]+)/i.exec(text) ?? /"Custom":(\d+)/.exec(text);
  if (custom) {
    const code = custom[0].includes("0x") ? parseInt(custom[1], 16) : Number(custom[1]);
    const msg = ERRORS.get(code);
    if (msg) return `${msg}.`;
  }
  if (/User rejected|rejected the request/i.test(text)) return "You declined the request in your wallet.";
  // Phantom's 4100: the wallet no longer treats this site as connected to that account
  // (it locked, or another account is selected there).
  if (/has not been authorized by the user|\b4100\b/i.test(text))
    return "Your wallet didn't let this site sign: it may be locked, or set to a different account than the one connected here. Open your wallet, select that account, reconnect if asked, and try again.";
  // SOL short (fees, rent, a transfer) is told apart from a token account short (the
  // token program's "insufficient funds", e.g. a placement fee); a bare 0x1 could be either.
  if (/insufficient lamports|insufficient funds for (fee|rent)|InsufficientFundsFor(Fee|Rent)/i.test(text)) return NOT_ENOUGH_SOL;
  if (/insufficient funds/i.test(text)) return `${NOT_ENOUGH_CASH} Get some on the Faucet page first.`;
  if (/0x1\b/i.test(text)) return `${NOT_ENOUGH_BALANCE} Get ${CASH} or devnet SOL on the Faucet page first.`;
  if (/AccountNotFound|could not find account/i.test(text)) return "Your wallet has no devnet SOL for fees yet.";
  if (/Blockhash not found|block height exceeded/i.test(text)) return "The network moved on before the transaction landed. Please try again.";
  return text.split("\n")[0].slice(0, 220);
}
