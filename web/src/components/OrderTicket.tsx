import { CheckCircle, Receipt } from "@phosphor-icons/react";
import { useEffect, useMemo, useState } from "react";
import { MAX_ORDER_SHARES, maxBuyLimit, minShares, quote, sharesForBudget } from "../lib/clearing";
import { marketTradingEnd } from "../lib/constants";
import { useSlot } from "../lib/data";
import { cents, duration, parseAmount, shares as fmtShares, slotsToSeconds, usd, utcDate } from "../lib/format";
import { lmsrState, pendingOrders } from "../lib/orderplan";
import type { BatchView, MarketView } from "../lib/types";
import { WalletNetworkHint } from "./WalletNetworkHint";
import { Hint } from "./bits";
import { Link } from "react-router";
import { CASH, collateralUnit, HAS_FAUCET } from "../lib/cash";
import { FinalityTimer, useTx } from "./tx";
import { useClock } from "./WebProof";

/** Room for the batch price to move (basis points): 2% by default, 5% at most (as the CLI). */
const SLIPPAGE = [100, 200, 500];
const DEFAULT_SLIPPAGE = 200;

/** What the ticket just placed, so the page can show it before any source reports it. */
export interface JustPlaced {
  batchId: number;
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  /** A buy's most it may spend (fee included); a sell's least it accepts. */
  limit: number;
  owner: string;
}

interface Placed {
  batchId: number;
  side: "yes" | "no";
  action: "buy" | "sell";
  shares: number;
  owner: string;
}

export function OrderTicket({ m, batches, holdings, usdc, onPlaced }: { m: MarketView; batches: BatchView[]; holdings: { yes: number; no: number } | null; usdc: number | null; onPlaced: (o: JustPlaced) => void }) {
  // Amounts are in the market's collateral. Only the app's own dollar is named and
  // checked against the wallet; any other token is shown by its address.
  const { isCash, unit } = collateralUnit(m.collateral_mint);
  const cash = isCash ? usdc : null;
  const slot = useSlot(400);
  const [side, setSide] = useState<"yes" | "no">("yes");
  const [action, setAction] = useState<"buy" | "sell">("buy");
  const [by, setBy] = useState<"budget" | "shares">("budget");
  const [text, setText] = useState("25");
  const [slip, setSlip] = useState(DEFAULT_SLIPPAGE);
  const now = useClock();
  const [placed, setPlaced] = useState<Placed | null>(null);
  const { run, progress, busy, actor, reset } = useTx();

  const effBy = action === "sell" ? "shares" : by;
  const amount = parseAmount(text, m.collateral_decimals);
  const state = useMemo(() => lmsrState(m), [m]);
  const pend = pendingOrders(m, batches, slot);
  // The placement fee: paid when the order is placed, filled or not (burned at clearing).
  const orderFee = BigInt(m.order_fee ?? 0);

  const q = useMemo(() => {
    if (!amount || amount <= 0n) return null;
    try {
      // "Spend at most" is a hard cap, placement fee included: shares are sized with slippage headroom and the limit is the rest of the budget.
      if (effBy === "budget") return amount > orderFee ? sharesForBudget(state, pend.orders, m.fee_bps, side, amount - orderFee, slip) : null;
      return quote(state, pend.orders, m.fee_bps, side, action, amount, slip);
    } catch {
      return null;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [amount, effBy, side, action, slip, state, m.fee_bps, orderFee, pend.batchId, pend.orders.length]);

  const held = holdings ? holdings[side] : 0;
  // The program refuses orders smaller than one whole share.
  const tooSmall = q !== null && q.shares < minShares(m.collateral_decimals);
  // Nor larger than MAX_ORDER_SHARES (OrderTooLarge): bigger trades go in as several orders.
  const tooBig = effBy !== "budget" && amount !== null && amount > MAX_ORDER_SHARES;
  const maxWholeShares = Number(MAX_ORDER_SHARES) / 10 ** m.collateral_decimals;
  // A buy's limit can't pass shares + shares/50 + 1 (BadLimit): a quote that needs more can't be placed.
  const overCap = q !== null && action === "buy" && q.amount + q.fee > maxBuyLimit(q.shares);
  // Most this order can take from the wallet: the limit (fees included) plus the placement fee.
  const atMost = q ? (action === "buy" ? q.suggestedLimit + orderFee : orderFee) : null;
  const tooMuch =
    action === "sell"
      ? (amount !== null && Number(amount) > held) || (cash !== null && Number(orderFee) > cash)
      : atMost !== null && cash !== null && Number(atMost) > cash;
  // Why the order can't be placed as entered (shown under the amount).
  const blocker = tooBig
    ? `At most ${maxWholeShares.toLocaleString()} shares per order.`
    : tooSmall
      ? "The smallest order is one share."
      : overCap
        ? "The price is too close to 1 for a buy."
        : tooMuch
          ? action === "sell" && amount !== null && Number(amount) > held
            ? "That's more than you hold."
            : `Not enough ${unit}.`
          : null;
  const closed = m.status !== "trading" || m.close_ts <= now;
  // Orders stop at the trading end (the program refuses them after it).
  const tradingEnd = marketTradingEnd(m);
  const halted = !closed && now >= tradingEnd;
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
      const batchId = (res.extra?.batch_id as number | undefined) ?? pend.batchId;
      setPlaced({ batchId, side, action, shares: Number(q.shares), owner: actor.address });
      onPlaced({ batchId, side, action, shares: Number(q.shares), limit: Number(q.suggestedLimit), owner: actor.address });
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
  if (halted) {
    return (
      <div className="card p-5" id="trade">
        <p className="text-[18px]">Orders have stopped</p>
        {m.trading_end_ts && m.trading_end_ts < m.close_ts ? (
          <p className="mt-2 text-[15px] text-soft">
            Its creator stopped trading at {utcDate(m.trading_end_ts)}, before the event, so nobody trades on what they've already seen. The result is still read at close, in{" "}
            <span className="num text-ink">{duration(Math.max(0, Math.ceil(m.close_ts - now)))}</span>.
          </p>
        ) : (
          <p className="mt-2 text-[15px] text-soft">
            New orders stop {Math.max(0, m.close_ts - tradingEnd)} seconds before close (or before a result can be published, if that comes first), so the last batch
            finishes before anyone could trade on a result that is already out. The market closes in{" "}
            <span className="num text-ink">{Math.max(0, Math.ceil(m.close_ts - now))} s</span>.
          </p>
        )}
      </div>
    );
  }

  return (
    <div className="card p-5" id="trade">
      <div className="tabs -mx-5 -mt-5 mb-5" role="tablist" aria-label="Buy or sell">
        <button type="button" role="tab" aria-selected={action === "buy"} onClick={() => setAction("buy")}>
          Buy
        </button>
        <button type="button" role="tab" aria-selected={action === "sell"} onClick={() => setAction("sell")}>
          Sell
        </button>
      </div>

      <div className="grid grid-cols-2 gap-2" role="group" aria-label="Outcome">
        <button type="button" className="choice" data-on={side === "yes" ? "yes" : undefined} aria-pressed={side === "yes"} onClick={() => setSide("yes")}>
          YES <span className="num ml-1 text-soft">{cents(m.price_yes)}</span>
        </button>
        <button type="button" className="choice" data-on={side === "no" ? "no" : undefined} aria-pressed={side === "no"} onClick={() => setSide("no")}>
          NO <span className="num ml-1 text-soft">{cents(1 - m.price_yes)}</span>
        </button>
      </div>

      {action === "buy" && (
        <div className="mt-4 flex items-center gap-3">
          <span className="text-[13px] text-muted" id="size-in">
            Size in
          </span>
          <div className="seg seg--quiet" role="group" aria-labelledby="size-in">
            <span className="seg__pill" style={{ width: "calc((100% - 6px) / 2)", transform: `translateX(${by === "budget" ? 0 : 100}%)` }} aria-hidden />
            <button type="button" aria-pressed={by === "budget"} onClick={() => setBy("budget")}>
              {unit}
            </button>
            <button type="button" aria-pressed={by === "shares"} onClick={() => setBy("shares")}>
              Shares
            </button>
          </div>
        </div>
      )}

      <div className="field mt-4">
        <label htmlFor="amount">{effBy === "budget" ? `Spend at most (${unit})` : `${action === "buy" ? "Buy" : "Sell"} this many ${side.toUpperCase()} shares`}</label>
        <div className="flex items-stretch gap-2">
          <input id="amount" className="input input--num min-w-0 flex-1 text-[20px]" inputMode="decimal" value={text} onChange={(e) => setText(e.target.value)} />
          <button
            type="button"
            className="btn btn--primary shrink-0 whitespace-nowrap px-5"
            disabled={busy || (!!actor.address && (!q || !!blocker))}
            aria-describedby={blocker ? "ticket-blocker" : undefined}
            onClick={place}
          >
            {!actor.address ? "Connect wallet" : busy ? "Waiting…" : `${action === "buy" ? "Buy" : "Sell"} ${side.toUpperCase()}`}
          </button>
        </div>
        <WalletNetworkHint />
        {actor.address && blocker && (
          <p id="ticket-blocker" className="text-[13px]" style={{ color: "var(--no)" }}>
            {blocker}
          </p>
        )}
        <div className="flex justify-between text-[13px] text-muted">
          <span>
            {action === "sell" ? `You hold ${fmtShares(held)} ${side.toUpperCase()}` : cash !== null ? `Wallet: ${usd(cash)} ${unit}` : actor.address ? (isCash ? "" : `This market pays in ${unit}, not ${CASH}`) : "Connect a wallet to trade"}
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
          <dt className="flex items-center gap-1 text-soft">
            Fee
            <Hint>
              Rate {(m.fee_bps / 10_000).toString()} × shares × p × (1 − p), paid to the market's liquidity provider: largest at 50/50, smaller as the price nears 0 or 1.
            </Hint>
          </dt>
          <dd className="num m-0">{q ? usd(q.fee) : "–"}</dd>
        </div>
        <div className="flex justify-between">
          <dt className="flex items-center gap-1 text-soft">
            Placement fee
            <Hint>Paid when the order is placed, whether it fills or not, and burned when the batch clears. It makes stuffing a batch with orders that can't fill cost something.</Hint>
          </dt>
          <dd className="num m-0">{usd(orderFee)}</dd>
        </div>
        <div className="flex justify-between">
          <dt className="text-soft">{action === "buy" ? "You pay, all fees included" : "You receive, after fees"}</dt>
          <dd className="num m-0">{q ? usd(action === "buy" ? q.amount + q.fee + orderFee : q.amount - q.fee - orderFee) : "–"} {unit}</dd>
        </div>
        <div className="flex items-center justify-between">
          <dt className="flex items-center gap-1 text-soft">
            {action === "buy" ? "You pay at most" : "You receive at least"}
            <Hint>
              {action === "buy"
                ? "Your limit plus the placement fee: the most this order can cost, trading and placement fees included. If the batch price would push past it, your order is left out and everything but the placement fee comes back."
                : "Your limit, after the trading fee, less the placement fee. If the batch price would pay less, your order is left out and your shares come back."}
            </Hint>
          </dt>
          <dd className="num m-0">
            {q ? usd(action === "buy" ? atMost! : q.suggestedLimit > orderFee ? q.suggestedLimit - orderFee : 0n) : "–"} {unit}
          </dd>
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
              {payout.toLocaleString("en-US", { maximumFractionDigits: 2 })} {unit}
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
        . Every YES order in the batch fills at one price and every NO order at one minus it; arriving first or last changes nothing.
      </p>

      {actor.address && tooMuch && !(action === "sell" && amount !== null && Number(amount) > held) && (
        <p className="mt-3 text-[14px] leading-relaxed text-soft">
          {isCash ? (
            <>
              This market trades in {unit}, and your wallet has {usd(cash ?? 0, m.collateral_decimals)}.
              {HAS_FAUCET && (
                <>
                  {" "}
                  <Link to="/faucet" className="link">
                    Get {unit} on the Faucet page
                  </Link>
                  .
                </>
              )}
            </>
          ) : null}
        </p>
      )}
      {q && action === "buy" && (
        <p className="mt-2 text-center text-[13px] text-muted">YES price after this batch: about {cents(q.priceYesAfter)}</p>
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
