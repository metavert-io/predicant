import { CheckCircle, CircleNotch, Info, X } from "@phosphor-icons/react";
import { useEffect, useRef } from "react";
import { collateralUnit } from "../lib/cash";
import { useSlot } from "../lib/data";
import { cents, duration, shares as fmtShares, slotsToSeconds, usd } from "../lib/format";
import { EVIDENCE_WAIT_SECS, waitsForEvidence, type Progress, type Stage } from "../lib/tradeprogress";
import type { MarketView } from "../lib/types";
import { useTx } from "./tx";

const ORDER: Stage[] = ["sent", "collecting", "clearing", "delivering", "landing", "done"];
const at = (s: Stage) => ORDER.indexOf(s);

type StepState = "done" | "current" | "todo";

function Step({ state, title, detail, children }: { state: StepState; title: string; detail?: string | null; children?: React.ReactNode }) {
  return (
    <li className="grid grid-cols-[20px_1fr] gap-3">
      <span className="flex h-[22px] items-center justify-center">
        {state === "done" ? (
          <CheckCircle size={18} weight="fill" style={{ color: "var(--yes)" }} aria-hidden />
        ) : state === "current" ? (
          <CircleNotch size={18} className="animate-spin" style={{ color: "var(--p-accent)" }} aria-hidden />
        ) : (
          <span className="h-2 w-2 rounded-full bg-white/20" aria-hidden />
        )}
      </span>
      <span className="min-w-0">
        <span className={`block text-[15px] ${state === "todo" ? "text-muted" : ""}`}>{title}</span>
        {detail && <span className="mt-0.5 block text-[13px] leading-snug text-soft">{detail}</span>}
        {children}
      </span>
    </li>
  );
}

/** "Buying 50 YES" while it runs; what landed once it has. */
function headline(p: Progress, unit: string): string {
  const { t, order: o, result } = p;
  const n = `${fmtShares(t.shares)} ${t.side.toUpperCase()}`;
  if (p.stage !== "done") return t.action === "buy" ? `Buying ${n}` : `Selling ${n}`;
  if (result === "refund") return t.action === "buy" ? `Not bought: ${usd(t.limit)} ${unit} back` : `Not sold: your ${n} are back`;
  if (t.action === "buy") return `${n} in your wallet`;
  // Delivered, but this page never saw how the batch cleared: no amount to show.
  if (result === null) return `Sold ${n}`;
  return `Sold ${n} for ${usd(Math.max(0, (o?.amount ?? 0) - (o?.fee ?? 0)))} ${unit}`;
}

/** What delivery brings: shares, a refund, or the money from a sale. */
function deliveryLine(p: Progress, unit: string): string {
  const { t, order: o, result } = p;
  if (result === "refund") return t.action === "buy" ? `Refund of ${usd(t.limit)} ${unit}` : `${fmtShares(t.shares)} ${t.side.toUpperCase()} back`;
  if (!o || result === null) return t.action === "buy" ? `${fmtShares(t.shares)} ${t.side.toUpperCase()}` : `the money from the sale`;
  if (t.action === "buy") {
    const unused = Math.max(0, o.limit - o.amount - o.fee);
    return `${fmtShares(o.shares)} ${t.side.toUpperCase()}${unused > 0 ? `, plus ${usd(unused)} ${unit} you set aside but didn't need` : ""}`;
  }
  return `${usd(Math.max(0, o.amount - o.fee))} ${unit}`;
}

function OneTrade({ m, p, onDismiss, onClaimed }: { m: MarketView; p: Progress; onDismiss: () => void; onClaimed: () => void }) {
  const slot = useSlot(250);
  const { unit } = collateralUnit(m.collateral_mint);
  const { run, busy, actor } = useTx();
  // A new order's card comes into view (only if it isn't already), so it's seen working.
  const ref = useRef<HTMLLIElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    if (r.top < 64 || r.top > window.innerHeight - 120) el.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, []);
  const s = at(p.stage);
  const state = (i: number): StepState => (s > i || p.stage === "done" ? "done" : s === i ? "current" : "todo");
  const left = p.closeSlot !== null ? p.closeSlot - slot : 0;
  const done = p.stage === "done";

  const sentDetail =
    p.stage === "sent"
      ? p.slow
        ? "Confirmed, but the market still doesn't show it. Check Portfolio before trying again."
        : "Confirmed on Solana. Waiting for the market to show it…"
      : "Confirmed on Solana.";
  const batchDetail =
    p.stage === "sent"
      ? null
      : p.stage === "collecting"
        ? left > 0
          ? `Collecting orders; closes in about ${duration(slotsToSeconds(left) + 1)}. Every order in it fills at one price.`
          : "Closing now."
        : "Closed for new orders.";
  const clearDetail =
    p.result === "filled"
      ? `Filled at ${p.price !== null ? cents(p.price) : "the batch price"} a share, the same as everyone on your side.`
      : p.result === "refund"
        ? "Left out: the price moved past your limit, so nothing was traded. Everything you put in comes back."
        : p.stage === "clearing"
          ? p.slow
            ? `Batch #${p.t.batchId} closed a while ago and no keeper has cleared it yet. Anyone can clear it; it usually takes seconds.`
            : waitsForEvidence(m)
              ? `It fills about ${EVIDENCE_WAIT_SECS} seconds after the batch's last order, so nobody can trade on a result someone has already seen. A keeper clears it then.`
              : "A keeper clears it in the next few seconds."
          : null;
  const deliverDetail =
    p.stage === "delivering"
      ? p.slow
        ? "A keeper hasn't delivered it yet. You can claim it yourself now."
        : `On its way to your wallet: ${deliveryLine(p, unit)}.`
      : p.stage === "landing"
        ? "Delivered. Updating your balances…"
        : done
          ? `Delivered: ${deliveryLine(p, unit)}.`
          : null;

  return (
    <li ref={ref} className="card scroll-mt-24 scroll-mb-6 p-4" style={{ background: "#12100d" }} data-testid="trade-progress" data-stage={p.stage}>
      <div className="flex items-start justify-between gap-3">
        <p className="flex items-center gap-2 text-[16px]">
          {done ? (
            p.result === "refund" ? (
              <Info size={18} style={{ color: "var(--p-accent)" }} aria-hidden />
            ) : (
              <CheckCircle size={18} weight="fill" style={{ color: "var(--yes)" }} aria-hidden />
            )
          ) : (
            <CircleNotch size={18} className="animate-spin" style={{ color: "var(--p-accent)" }} aria-hidden />
          )}
          {headline(p, unit)}
        </p>
        <button type="button" className="-m-1 shrink-0 p-1 text-muted hover:text-ink" onClick={onDismiss} aria-label={done ? "Dismiss" : "Hide this (the order keeps going)"} title={done ? "Dismiss" : "Hide (the order keeps going)"}>
          <X size={16} aria-hidden />
        </button>
      </div>
      {p.stage === "collecting" && left > 0 && p.batch && (
        <div className="mt-3 h-1 overflow-hidden rounded-full bg-white/10" aria-hidden>
          <div
            className="h-full rounded-full transition-[width] duration-200 ease-linear"
            style={{ width: `${Math.max(0, Math.min(1, left / Math.max(1, p.batch.close_slot - p.batch.open_slot))) * 100}%`, background: "var(--p-accent)" }}
          />
        </div>
      )}
      <ol className="mt-3 grid gap-2.5">
        <Step state={p.stage === "sent" ? "current" : "done"} title="Order sent" detail={sentDetail} />
        <Step state={state(1)} title={`In batch #${p.t.batchId}`} detail={batchDetail} />
        <Step state={p.result ? "done" : p.stage === "clearing" ? "current" : "todo"} title="Batch clears" detail={clearDetail} />
        <Step state={done ? "done" : p.stage === "delivering" || p.stage === "landing" ? "current" : "todo"} title={p.result === "refund" ? "Refund delivered" : "Delivered to your wallet"} detail={deliverDetail}>
          {p.stage === "delivering" && p.slow && p.order && (
            <button
              type="button"
              className="btn btn--secondary btn--sm mt-2"
              disabled={busy}
              onClick={async () => {
                if (!actor.address) return actor.connect();
                const r = await run(
                  { type: "claim", payer: actor.address, market: m, batchId: p.t.batchId, index: p.order!.index, owner: p.order!.owner, side: p.order!.side },
                  { success: "Delivered to your wallet" },
                );
                if (r) onClaimed();
              }}
            >
              Claim now
            </button>
          )}
        </Step>
      </ol>
    </li>
  );
}

/** Orders this page placed, step by step from "sent" to "in your wallet". */
export function TradeProgressList({ m, progress, onDismiss, onClaimed }: { m: MarketView; progress: Progress[]; onDismiss: (id: string) => void; onClaimed: () => void }) {
  if (!progress.length) return null;
  return (
    <ul className="grid gap-3" aria-live="polite" aria-label="Your orders in progress">
      {progress.map((p) => (
        <OneTrade key={p.t.id} m={m} p={p} onDismiss={() => onDismiss(p.t.id)} onClaimed={onClaimed} />
      ))}
    </ul>
  );
}
