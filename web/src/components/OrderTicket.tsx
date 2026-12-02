import { CheckCircle, Receipt } from "@phosphor-icons/react";
import { useEffect, useMemo, useState } from "react";
import { PendingOrder, quote, sharesForBudget } from "../lib/clearing";
import { SIDE } from "../lib/constants";
import { useSlot } from "../lib/data";
import { cents, duration, parseAmount, pct, shares as fmtShares, slotsToSeconds, usd } from "../lib/format";
import { LmsrState, stateFromPrice } from "../lib/lmsr";
import type { BatchView, MarketView } from "../lib/types";
import { Hint } from "./bits";
import { FinalityTimer, useTx } from "./tx";

export function lmsrState(m: MarketView): LmsrState {
  if (m.q_yes !== undefined && m.q_no !== undefined) return { qYes: Number(m.q_yes), qNo: Number(m.q_no), b: m.b };
  return stateFromPrice(m.b, m.price_yes);
}

/** Pending orders of the batch that is still collecting (what a new order would clear with). */
export function pendingOrders(m: MarketView, batches: BatchView[], slot: number): { batchId: number; joining: boolean; orders: PendingOrder[] } {
  const open = m.open_batch && slot < m.open_batch.close_slot ? batches.find((b) => b.id === m.open_batch!.id && b.status === "open") : undefined;
  if (open) {
    return {
      batchId: open.id,
      joining: true,
      orders: open.orders.filter((o) => o.state === "pending").map((o) => ({ side: o.side === "yes" ? SIDE.yes : SIDE.no, isBuy: o.action === "buy", shares: BigInt(o.shares), limit: BigInt(o.limit) })),
    };
  }
  return { batchId: m.next_batch_id, joining: false, orders: [] };
}

const SLIPPAGE = [50, 100, 300];

interface Placed {
  batchId: number;
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  owner: string;
}

export function OrderTicket({ m, batches, holdings, usdc, onPlaced }: { m: MarketView; batches: BatchView[]; holdings: { yes: number; no: number } | null; usdc: number | null; onPlaced: () => void }) {
  const slot = useSlot(400);
  const [side, setSide] = useState<"yes" | "no">("yes");
  const [action, setAction] = useState<"buy" | "sell">("buy");
  const [by, setBy] = useState<"budget" | "shares">("budget");
  const [text, setText] = useState("25");
  const [slip, setSlip] = useState(100);
  const [placed, setPlaced] = useState<Placed | null>(null);
  const { run, progress, busy, actor, reset } = useTx();

  const effBy = action === "sell" ? "shares" : by;
  const amount = parseAmount(text, m.collateral_decimals);
  const state = useMemo(() => lmsrState(m), [m]);
  const pend = pendingOrders(m, batches, slot);

  const q = useMemo(() => {
    if (!amount || amount <= 0n) return null;
    try {
      if (effBy === "budget") {
        // "Spend at most" is a hard cap: size the order so the limit, slippage included, fits the budget.
        const sized = sharesForBudget(state, pend.orders, m.fee_bps, side, (amount * 10_000n) / BigInt(10_000 + slip), slip);
        return sized ? { ...sized, suggestedLimit: sized.suggestedLimit > amount ? amount : sized.suggestedLimit } : null;
      }
      return quote(state, pend.orders, m.fee_bps, side, action, amount, slip);
    } catch {
      return null;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [amount, effBy, side, action, slip, state, m.fee_bps, pend.batchId, pend.orders.length]);

  const held = holdings ? holdings[side] : 0;
  const tooMuch = action === "sell" ? amount !== null && Number(amount) > held : q !== null && usdc !== null && Number(q.suggestedLimit) > usdc;
  const closed = m.status !== "trading" || m.close_ts <= Date.now() / 1000;
  const batchLeft = pend.joining && m.open_batch ? m.open_batch.close_slot - slot : m.batch_slots;
  const payout = q ? Number(q.shares) / 10 ** m.collateral_decimals : 0;

  useEffect(() => {
    setText(action === "sell" ? (held ? String(Math.floor(held / 10 ** m.collateral_decimals)) : "10") : by === "budget" ? "25" : "50");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [action, by]);

  async function place() {
    if (!q || !actor.address) {
      actor.connect();
      return;
    }
    const res = await run({
      type: "order",
      owner: actor.address,
      market: m,
      batchId: pend.batchId,
      side,
      action,
      shares: q.shares,
      limit: q.suggestedLimit,
      slippageBps: slip,
    });
    if (res) {
      setPlaced({ batchId: (res.extra?.batch_id as number | undefined) ?? pend.batchId, side, action, shares: Number(q.shares), owner: actor.address });
      onPlaced();
    }
  }

  // The receipt: find our order in its batch once the batch has cleared.
  const receipt = useMemo(() => {
    if (!placed) return null;
    const b = batches.find((x) => x.id === placed.batchId);
    if (!b) return { state: "waiting" as const };
    const mine = [...b.orders].reverse().find((o) => o.owner === placed.owner && o.shares === placed.shares && o.side === placed.side);
    if (b.status !== "cleared" || !mine) return { state: "waiting" as const, batch: b };
    const sameSide = b.orders.filter((o) => o.side === mine.side && o.state !== "excluded").length;
    return { state: mine.state === "excluded" ? ("excluded" as const) : ("filled" as const), batch: b, order: mine, sameSide };
  }, [placed, batches]);

  // After close the settlement panel takes this place.
  if (closed) return null;

  return (
    <div className="card p-5" id="trade">
      <div className="grid grid-cols-2 gap-2" role="group" aria-label="Outcome">
        <button type="button" className="choice" data-on={side === "yes" ? "yes" : undefined} aria-pressed={side === "yes"} onClick={() => setSide("yes")}>
          YES <span className="num ml-1 text-soft">{cents(m.price_yes)}</span>
        </button>
        <button type="button" className="choice" data-on={side === "no" ? "no" : undefined} aria-pressed={side === "no"} onClick={() => setSide("no")}>
          NO <span className="num ml-1 text-soft">{cents(1 - m.price_yes)}</span>
        </button>
      </div>

      <div className="mt-4 flex flex-wrap items-center justify-between gap-2">
        <div className="seg" role="group" aria-label="Buy or sell">
          <span className="seg__pill" style={{ width: "calc((100% - 6px) / 2)", transform: `translateX(${action === "buy" ? 0 : 100}%)` }} aria-hidden />
          <button type="button" aria-pressed={action === "buy"} onClick={() => setAction("buy")}>
            Buy
          </button>
          <button type="button" aria-pressed={action === "sell"} onClick={() => setAction("sell")}>
            Sell
          </button>
        </div>
        {action === "buy" && (
          <div className="seg" role="group" aria-label="Order size in">
            <span className="seg__pill" style={{ width: "calc((100% - 6px) / 2)", transform: `translateX(${by === "budget" ? 0 : 100}%)` }} aria-hidden />
            <button type="button" aria-pressed={by === "budget"} onClick={() => setBy("budget")}>
              USDC
            </button>
            <button type="button" aria-pressed={by === "shares"} onClick={() => setBy("shares")}>
              Shares
            </button>
          </div>
        )}
      </div>

      <div className="field mt-4">
        <label htmlFor="amount">{effBy === "budget" ? "Spend at most (USDC)" : `${action === "buy" ? "Buy" : "Sell"} this many ${side.toUpperCase()} shares`}</label>
        <input id="amount" className="input input--num text-[20px]" inputMode="decimal" value={text} onChange={(e) => setText(e.target.value)} />
        <div className="flex justify-between text-[13px] text-muted">
          <span>
            {action === "sell" ? `You hold ${fmtShares(held)} ${side.toUpperCase()}` : usdc !== null ? `Wallet: ${usd(usdc)} USDC` : actor.address ? "" : "Connect a wallet to trade"}
          </span>
          {action === "sell" && held > 0 && (
            <button type="button" className="link text-[13px]" onClick={() => setText(String(held / 10 ** m.collateral_decimals))}>
              Sell all
            </button>
          )}
        </div>
      </div>

      <dl className="mt-4 grid gap-2 text-[15px]">
        <div className="flex justify-between">
          <dt className="text-soft">{action === "buy" ? "Shares you get" : "Shares you sell"}</dt>
          <dd className="num m-0">{q ? fmtShares(q.shares) : "–"}</dd>
        </div>
        <div className="flex justify-between">
          <dt className="text-soft">Average price</dt>
          <dd className="num m-0">{q ? cents(q.avgPrice) : "–"}</dd>
        </div>
        <div className="flex justify-between">
          <dt className="text-soft">Fee ({(m.fee_bps / 100).toFixed(m.fee_bps % 100 ? 1 : 0)}%)</dt>
          <dd className="num m-0">{q ? usd(q.fee) : "–"}</dd>
        </div>
        <div className="flex justify-between">
          <dt className="text-soft">{action === "buy" ? "You pay" : "You receive"}</dt>
          <dd className="num m-0">{q ? usd(action === "buy" ? q.amount + q.fee : q.amount - q.fee) : "–"} USDC</dd>
        </div>
        <div className="flex items-center justify-between">
          <dt className="flex items-center gap-1 text-soft">
            {action === "buy" ? "Worst case" : "Least you accept"}
            <Hint>
              The batch price can move if others join the same batch. Your order carries this limit; if the batch price would break it, your order is left out and
              your money comes back in full.
            </Hint>
          </dt>
          <dd className="num m-0">{q ? usd(q.suggestedLimit) : "–"} USDC</dd>
        </div>
        <div className="flex items-center justify-between">
          <dt className="text-soft">Room for price moves</dt>
          <dd className="m-0 flex gap-1">
            {SLIPPAGE.map((s) => (
              <button
                key={s}
                type="button"
                aria-pressed={slip === s}
                onClick={() => setSlip(s)}
                className="num h-8 rounded-sm px-2 text-[13px]"
                style={{ background: slip === s ? "rgb(255 255 255 / .12)" : "transparent", color: slip === s ? "var(--p-ink)" : "var(--p-muted)" }}
              >
                {s / 100}%
              </button>
            ))}
          </dd>
        </div>
        {action === "buy" && q && (
          <div className="flex justify-between border-t border-line pt-2">
            <dt className="text-soft">If {side.toUpperCase()} wins you get</dt>
            <dd className="num m-0" style={{ color: side === "yes" ? "var(--yes)" : "var(--no)" }}>
              {payout.toLocaleString("en-US", { maximumFractionDigits: 2 })} USDC
            </dd>
          </div>
        )}
      </dl>

      <p className="mt-4 text-[14px] leading-snug text-soft">
        Your order joins batch <span className="num text-ink">#{pend.batchId}</span>
        {pend.joining ? (
          <>
            {" "}
            with {pend.orders.length} other order{pend.orders.length === 1 ? "" : "s"}, closing in <span className="num text-ink">{duration(slotsToSeconds(Math.max(0, batchLeft)))}</span>
          </>
        ) : (
          <> and opens it for {duration(slotsToSeconds(m.batch_slots))}</>
        )}
        . It fills at the same price as everyone else on your side of the batch; arriving first or last changes nothing.
      </p>

      <button type="button" className="btn btn--primary btn--block mt-4" disabled={busy || (!!actor.address && (!q || tooMuch))} onClick={place}>
        {!actor.address ? "Connect wallet to trade" : busy ? "Waiting…" : tooMuch ? (action === "sell" ? "More than you hold" : "Not enough USDC") : `${action === "buy" ? "Buy" : "Sell"} ${side.toUpperCase()}`}
      </button>
      {q && action === "buy" && (
        <p className="mt-2 text-center text-[13px] text-muted">Price after this batch: about {pct(q.priceYesAfter, 1)} YES</p>
      )}

      {progress && (
        <div className="mt-4">
          <FinalityTimer progress={progress} />
        </div>
      )}

      {placed && receipt && (
        <div className="card mt-4 p-4" style={{ background: "#12100d" }} aria-live="polite">
          {receipt.state === "waiting" ? (
            <p className="flex items-center gap-2 text-[15px] text-soft">
              <Receipt size={18} aria-hidden /> In batch #{placed.batchId}. Waiting for it to close and clear…
            </p>
          ) : receipt.state === "excluded" ? (
            <p className="text-[15px]">
              Batch #{placed.batchId} cleared at a price past your limit, so your order was left out. Everything you put in comes back to you.
            </p>
          ) : (
            <div>
              <p className="flex items-center gap-2 text-[16px]">
                <CheckCircle size={18} weight="fill" style={{ color: "var(--yes)" }} aria-hidden /> Filled in batch #{placed.batchId}
              </p>
              <p className="mt-2 text-[15px] text-soft">
                You paid <span className="num text-ink">{cents(receipt.order!.amount / receipt.order!.shares)}</span> a share, the same as{" "}
                {receipt.sameSide! > 1 ? `all ${receipt.sameSide} ${receipt.order!.side.toUpperCase()} orders` : "anyone else on your side"} in this batch.
                {receipt.order!.state === "claimed" ? " Your shares are in your wallet." : " A keeper delivers your shares in a moment; you can also claim them yourself below."}
              </p>
            </div>
          )}
          <button
            type="button"
            className="link mt-3 text-[14px]"
            onClick={() => {
              setPlaced(null);
              reset();
            }}
          >
            Start a new order
          </button>
        </div>
      )}
    </div>
  );
}
