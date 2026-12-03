/**
 * Sign, send and time transactions. The finality timer shows times measured
 * here from the moment the signed transaction is handed to the RPC: when the
 * RPC first reports it processed, confirmed (supermajority vote) and
 * finalized. Nothing is estimated or made up; in demo mode the timer says the
 * numbers are simulated.
 */
import { Connection, SendTransactionError, Transaction } from "@solana/web3.js";
import idl from "../idl/predicant.json";
import { CASH } from "./cash";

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

/** Poll signature status quickly until finalized (or timeout). Calls onUpdate on every new stage. */
export async function trackSignature(
  connection: Connection,
  t: TxTiming,
  onUpdate: () => void,
  opts: { untilFinalized: boolean; timeoutMs?: number } = { untilFinalized: true },
): Promise<void> {
  const deadline = t.sentAt + (opts.timeoutMs ?? 90_000);
  while (now() < deadline) {
    const res = await connection.getSignatureStatuses([t.signature]).catch(() => null);
    const st = res?.value[0];
    const elapsed = now() - t.sentAt;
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
    // Poll fast until confirmed, then gently until finalized.
    await new Promise((r) => setTimeout(r, t.confirmedMs === undefined ? 120 : 400));
  }
  if (t.confirmedMs === undefined) t.error = "Not confirmed in time. It may still land; check the explorer.";
  onUpdate();
}

/**
 * Sign every transaction (one wallet prompt when the wallet supports it), then
 * send them in order, each confirmed before the next. The last one keeps
 * being tracked to finalized in the background.
 */
export async function signAndSend(
  connection: Connection,
  wallet: Signer,
  txs: Transaction[],
  onProgress: (p: SendProgress) => void,
): Promise<TxTiming[]> {
  const timings: TxTiming[] = [];
  const report = (phase: SendProgress["phase"], index: number, error?: string) =>
    onProgress({ phase, index, total: txs.length, timings: timings.map((t) => ({ ...t })), error });

  report("signing", 0);
  // Fresh blockhash for anything built earlier than a few seconds ago.
  const { blockhash, lastValidBlockHeight } = await connection.getLatestBlockhash("confirmed");
  for (const tx of txs) {
    tx.recentBlockhash = blockhash;
    tx.lastValidBlockHeight = lastValidBlockHeight;
    if (!tx.feePayer) throw new Error("Transaction has no fee payer.");
  }
  const signed = txs.length > 1 && wallet.signAllTransactions ? await wallet.signAllTransactions(txs) : [];
  for (let i = 0; i < txs.length; i++) {
    const tx = signed[i] ?? (await wallet.signTransaction(txs[i]));
    report("sending", i);
    let signature: string;
    const sentAt = now();
    try {
      signature = await connection.sendRawTransaction(tx.serialize(), { skipPreflight: false, preflightCommitment: "processed", maxRetries: 5 });
    } catch (err) {
      const msg = await friendlyError(err, connection);
      report("error", i, msg);
      throw new Error(msg);
    }
    const t: TxTiming = { signature, sentAt };
    timings.push(t);
    report("confirming", i);
    const last = i === txs.length - 1;
    const tracking = trackSignature(connection, t, () => report(t.error ? "error" : t.finalizedMs !== undefined && last ? "done" : "confirming", i, t.error), {
      untilFinalized: true,
    });
    // Wait for confirmation before the next transaction; keep tracking the last one to finalized.
    while (t.confirmedMs === undefined && !t.error) await new Promise((r) => setTimeout(r, 50));
    if (t.error) {
      await tracking;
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
  const text = `${err instanceof Error ? err.message : String(err)}\n${logs.join("\n")}`;
  const anchorMsg = /Error Message: ([^\n.]+)/.exec(text);
  if (anchorMsg) return `${anchorMsg[1]}.`;
  const custom = /custom program error: 0x([0-9a-f]+)/i.exec(text) ?? /"Custom":(\d+)/.exec(text);
  if (custom) {
    const code = custom[0].includes("0x") ? parseInt(custom[1], 16) : Number(custom[1]);
    const msg = ERRORS.get(code);
    if (msg) return `${msg}.`;
  }
  if (/User rejected|rejected the request/i.test(text)) return "You declined the request in your wallet.";
  if (/insufficient (funds|lamports)|0x1\b/i.test(text)) return `Not enough balance for this. Get ${CASH} or devnet SOL on the Faucet page first.`;
  if (/AccountNotFound|could not find account/i.test(text)) return "Your wallet has no devnet SOL for fees yet.";
  if (/Blockhash not found|block height exceeded/i.test(text)) return "The network moved on before the transaction landed. Please try again.";
  return text.split("\n")[0].slice(0, 220);
}
