import { HourglassMedium } from "@phosphor-icons/react";
import { collateralUnit } from "../lib/cash";
import { useSlot } from "../lib/data";
import { duration, shares as fmtShares, slotsToSeconds, usd } from "../lib/format";
import type { MarketView, PendingOrderEntry } from "../lib/types";

/** One pending order in plain words: what it holds, and when it fills. */
export function pendingLine(p: PendingOrderEntry, unit: string): string {
  const o = p.order;
  const side = o.side.toUpperCase();
  return o.action === "buy"
    ? `Pending in batch #${p.batch_id}: up to ${usd(o.limit)} ${unit} for ${fmtShares(o.shares)} ${side}.`
    : `Pending in batch #${p.batch_id}: selling ${fmtShares(o.shares)} ${side}.`;
}

export function whenLine(p: PendingOrderEntry, slot: number): string {
  const left = p.close_slot - slot;
  const when = p.close_slot > 0 && left > 0 ? `in about ${duration(slotsToSeconds(left) + 1)}` : "in a few seconds";
  return p.order.action === "buy" ? `It fills when the batch clears, ${when}.` : `The money arrives when the batch clears, ${when}.`;
}

/** This wallet's orders still in an open batch, including ones it just sent. */
export function PendingList({ m, pending }: { m: MarketView; pending: Array<PendingOrderEntry & { optimistic?: boolean }> }) {
  const slot = useSlot(500);
  const { unit } = collateralUnit(m.collateral_mint);
  if (!pending.length) return null;
  return (
    <div className="card p-5" aria-live="polite" data-testid="pending-orders">
      <p className="flex items-center gap-2 text-[18px]">
        <HourglassMedium size={18} aria-hidden style={{ color: "var(--p-accent)" }} /> Waiting for the batch
      </p>
      <ul className="mt-3 grid gap-2">
        {pending.map((p, i) => (
          <li key={p.optimistic ? `sent-${p.batch_id}-${i}` : `${p.batch_id}-${p.order.index}`} className="border-t border-line pt-2 text-[15px]">
            <p>{pendingLine(p, unit)}</p>
            <p className="mt-0.5 text-[14px] text-soft">
              {whenLine(p, slot)}
              {p.optimistic && <span className="text-muted"> Sent; waiting for the network to show it.</span>}
            </p>
          </li>
        ))}
      </ul>
    </div>
  );
}
