import { ArrowSquareOut, CheckCircle, CircleNotch, WarningCircle } from "@phosphor-icons/react";
import { useCallback, useEffect, useState } from "react";
import type { Action } from "../lib/actions";
import { config, explorerUrl } from "../lib/config";
import { useData } from "../lib/data";
import { ms } from "../lib/format";
import type { Transaction } from "@solana/web3.js";
import type { ChainSource } from "../lib/chain";
import type { SendProgress, Signer } from "../lib/send";
import { useActor } from "../lib/wallet";
import { isCancelled } from "../lib/walletwait";
import { useDialog } from "./Dialog";

export interface TxOpts {
  /** Toast when it lands. */
  success?: string;
  /** A failure in the caller's own words (null: keep the message as it is). */
  explain?: (message: string) => string | null;
}

/** Run an action: connect if needed, sign, send, and keep the measured progress. */
export function useTx() {
  const { submit, sendBuilt } = useData();
  const actor = useActor();
  const { toast } = useDialog();
  const [progress, setProgress] = useState<SendProgress | null>(null);
  const [busy, setBusy] = useState(false);

  const go = useCallback(
    async <R,>(send: (signer: Signer) => Promise<R>, opts: TxOpts): Promise<R | null> => {
      if (!actor.signer || !actor.address) {
        actor.connect();
        return null;
      }
      setBusy(true);
      setProgress(null);
      try {
        const r = await send(actor.signer);
        if (opts.success) toast({ title: opts.success, tone: "ok" });
        return r;
      } catch (e) {
        // The visitor called it off before the wallet answered: nothing failed.
        if (isCancelled(e)) {
          setProgress(null);
          return null;
        }
        const raw = e instanceof Error ? e.message : String(e);
        const msg = opts.explain?.(raw) ?? raw;
        toast({ title: "That did not go through", body: msg, tone: "error" });
        setProgress((p) => (p ? { ...p, phase: "error", error: msg } : null));
        return null;
      } finally {
        setBusy(false);
      }
    },
    [actor, toast],
  );

  /** A protocol action, built by the active source. */
  const run = useCallback((action: Action, opts: TxOpts = {}) => go((signer) => submit(action, signer, setProgress), opts), [go, submit]);

  /** Transactions built here (e.g. a plain SOL transfer), through the same signing path. */
  const send = useCallback(
    (build: (chain: ChainSource) => Promise<Transaction[]>, opts: TxOpts = {}) => go((signer) => sendBuilt(build, signer, setProgress), opts),
    [go, sendBuilt],
  );

  return { run, send, progress, busy, reset: () => setProgress(null), actor };
}

function useNow(active: boolean) {
  const [now, setNow] = useState(() => performance.now());
  useEffect(() => {
    if (!active) return;
    let raf = 0;
    const loop = () => {
      setNow(performance.now());
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  }, [active]);
  return now;
}

/**
 * Measured times for the last transaction: processed, confirmed, finalized,
 * each from the moment the signed transaction reached the RPC.
 */
export function FinalityTimer({ progress, compact = false }: { progress: SendProgress; compact?: boolean }) {
  const t = progress.timings[progress.timings.length - 1];
  const waiting = !!t && t.finalizedMs === undefined && !t.error && progress.phase !== "error";
  const now = useNow(waiting);
  const elapsed = t ? now - t.sentAt : 0;

  // One line, once the order is in and the trade's own progress is shown below.
  if (compact && t && !t.error && progress.phase !== "error") {
    const part = (name: string, at: number | undefined) =>
      at !== undefined ? (
        <span>
          {name} <span className="num text-ink">{ms(at)}</span>
        </span>
      ) : (
        <span className="inline-flex items-center gap-1">
          {name} <CircleNotch size={12} className="animate-spin" aria-hidden />
        </span>
      );
    return (
      <p className="flex flex-wrap items-center justify-center gap-x-3 gap-y-1 text-[13px] text-muted" aria-live="polite">
        {part("Confirmed", t.confirmedMs)}
        <span aria-hidden>·</span>
        {part("Finalized", t.finalizedMs)}
        {progress.simulated && <span>(simulated)</span>}
        {t.signature !== "demo" && (
          <a className="link inline-flex items-center gap-1" href={explorerUrl("tx", t.signature)} target="_blank" rel="noreferrer">
            Explorer <ArrowSquareOut size={12} aria-hidden />
          </a>
        )}
      </p>
    );
  }
  const steps: Array<[string, number | undefined, string]> = [
    ["Processed", t?.processedMs, "A leader included it in a block"],
    ["Confirmed", t?.confirmedMs, "A supermajority of stake voted for that block"],
    ["Finalized", t?.finalizedMs, "It can no longer be rolled back"],
  ];
  const before = progress.phase === "signing" ? "Waiting for your wallet" : progress.phase === "sending" ? "Sending to Solana" : null;

  return (
    <div className="card p-4" style={{ background: "#12100d" }} aria-live="polite">
      <div className="flex items-center justify-between gap-3">
        <p className="text-[15px] font-medium">
          {progress.total > 1 ? `Transaction ${Math.min(progress.index + 1, progress.total)} of ${progress.total}` : "Your transaction"}
        </p>
        {t && t.signature !== "demo" && (
          <a className="link inline-flex items-center gap-1 text-[14px]" href={explorerUrl("tx", t.signature)} target="_blank" rel="noreferrer">
            Explorer <ArrowSquareOut size={14} aria-hidden />
          </a>
        )}
      </div>
      {progress.phase === "error" && !t ? (
        // It stopped before anything was sent (the wallet refused, or the send was turned down).
        <p className="mt-3 flex items-start gap-2 text-[14px]" style={{ color: "var(--no)" }}>
          <WarningCircle size={16} className="mt-0.5 shrink-0" aria-hidden /> {progress.error ?? "It wasn't sent."} Nothing was sent, so nothing was charged.
        </p>
      ) : before && !t ? (
        <p className="mt-3 flex items-center gap-2 text-[15px] text-soft">
          <CircleNotch size={16} className="animate-spin" aria-hidden /> {before}
        </p>
      ) : (
        <ol className="mt-3 grid gap-2">
          {steps.map(([name, at, hint], i) => {
            const done = at !== undefined;
            const current = !done && !t?.error && (i === 0 || steps[i - 1][1] !== undefined);
            return (
              <li key={name} className="grid grid-cols-[20px_1fr_auto] items-center gap-3">
                {done ? (
                  <CheckCircle size={18} weight="fill" style={{ color: "var(--yes)" }} aria-hidden />
                ) : current ? (
                  <CircleNotch size={18} className="animate-spin text-muted" aria-hidden />
                ) : (
                  <span className="mx-auto h-2 w-2 rounded-full bg-white/20" aria-hidden />
                )}
                <span>
                  <span className="block text-[15px]">{name}</span>
                  <span className="block text-[13px] text-muted">{hint}</span>
                </span>
                <span className="num text-[15px]" style={{ color: done ? "var(--p-ink)" : "var(--p-muted)" }}>
                  {done ? ms(at!) : current && t ? ms(elapsed) : ""}
                </span>
              </li>
            );
          })}
        </ol>
      )}
      {t?.error && (
        <p className="mt-3 flex items-start gap-2 text-[14px]" style={{ color: "var(--no)" }}>
          <WarningCircle size={16} className="mt-0.5 shrink-0" aria-hidden /> {progress.error ?? t.error}
        </p>
      )}
      <p className="mt-3 text-[13px] leading-snug text-muted">
        {progress.simulated
          ? "Simulated in demo mode: no transaction was sent, so these times are not measurements."
          : `Measured from your browser on ${config.cluster}. Solana's Alpenglow consensus targets about 150 ms to finality on mainnet.`}
      </p>
    </div>
  );
}
