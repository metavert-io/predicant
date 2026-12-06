import { CheckCircle, Drop } from "@phosphor-icons/react";
import { useEffect, useState } from "react";
import { Link } from "react-router";
import { useBalances } from "../lib/balances";
import { HAS_FAUCET } from "../lib/cash";
import { useData } from "../lib/data";
import { claimLabel, claimToast, claimWaitSecs, solOffer, waitText } from "../lib/faucet";
import { faucetRefusal, sellFeeNote } from "../lib/sellfee";
import type { FaucetClaim, FaucetStatus } from "../lib/types";
import { useActor } from "../lib/wallet";

const CASH_PER_CLAIM = 100_000_000;

/**
 * Under the order ticket when a sell can't pay the market's placement fee: what
 * selling needs, what the wallet has, and one button that claims test pUSDC from
 * the faucet right here. The balances are read again after the claim, and the
 * ticket turns its Sell button back on when the pUSDC arrives.
 */
export function SellFeeNote({ orderFee, cash, unit, decimals, isCash }: {
  orderFee: number;
  cash: number;
  unit: string;
  decimals: number;
  /** The market trades in the app's own dollar (the one the faucet sends). */
  isCash: boolean;
}) {
  const { faucet, faucetStatus, gateway } = useData();
  const { reload } = useBalances();
  const actor = useActor();
  const owner = actor.address;
  const [status, setStatus] = useState<{ s: FaucetStatus; at: number } | null>(null);
  const [claim, setClaim] = useState<{ state: "idle" | "busy" | "sent" | "error"; res?: FaucetClaim; note?: string }>({ state: "idle" });

  const offersFaucet = HAS_FAUCET && isCash;
  // The faucet's answer for this wallet: when its next claim opens (its clock decides).
  const [statusRead, setStatusRead] = useState(0);
  useEffect(() => {
    if (!offersFaucet || !owner || !faucetStatus) return;
    let alive = true;
    faucetStatus(owner)
      .then((s) => alive && setStatus({ s, at: Math.floor(Date.now() / 1000) }))
      .catch(() => alive && setStatus(null));
    return () => {
      alive = false;
    };
  }, [offersFaucet, owner, faucetStatus, statusRead]);

  async function getCash() {
    if (!faucet || !owner) return;
    setClaim({ state: "busy" });
    try {
      const res = await faucet(owner);
      setClaim({ state: "sent", res });
      reload();
    } catch (e) {
      setClaim({ state: "error", note: faucetRefusal(e instanceof Error ? e.message : String(e)) });
      setStatusRead((n) => n + 1);
    }
  }

  const amount = status?.s.amount ?? CASH_PER_CLAIM;
  const wait = status ? claimWaitSecs(status.s, Math.floor(Date.now() / 1000), status.at) : 0;

  return (
    <div className="mt-3 rounded-md border p-3 text-[14px] leading-relaxed" style={{ borderColor: "var(--p-accent)" }} role="status" id="sell-fee-note" data-testid="sell-fee-note">
      <p className="text-soft">{sellFeeNote(orderFee, cash, unit, decimals)}</p>
      {!offersFaucet ? (
        <p className="mt-2 text-soft">Add some {unit} to this wallet, then sell.</p>
      ) : claim.state === "sent" && claim.res ? (
        <p className="mt-2 flex items-start gap-2" style={{ color: "var(--yes)" }} data-testid="sell-fee-sent">
          <CheckCircle size={18} weight="fill" className="mt-0.5 shrink-0" aria-hidden />
          <span>
            {claimToast(claim.res, amount).title.replace(/ sent$/, "")} {(claim.res.sol_sent ?? 0) > 0 ? "are" : "is"} on the way. Sell turns on when it arrives.
          </span>
        </p>
      ) : !faucet ? (
        <p className="mt-2 text-soft">
          {gateway === "checking" ? "Checking the faucet…" : "The faucet runs on Predicant's gateway, which isn't reachable right now. Try again in a minute, or "}
          {gateway !== "checking" && (
            <>
              <Link to="/faucet" className="link">
                open the Faucet page
              </Link>
              .
            </>
          )}
        </p>
      ) : wait > 0 ? (
        <p className="mt-2 text-soft" data-testid="sell-fee-wait">
          The faucet sends to each wallet once an hour, and this wallet has used it. Its next claim opens in {waitText(wait)}; until then this wallet can't pay
          the fee, so it can't sell here.
        </p>
      ) : (
        <>
          <button
            type="button"
            className="btn btn--primary btn--sm mt-3 max-sm:h-11 max-sm:w-full"
            disabled={claim.state === "busy"}
            onClick={getCash}
            data-testid="sell-fee-claim"
          >
            <Drop size={16} aria-hidden />
            {claim.state === "busy" ? "Sending…" : `${claimLabel(amount, solOffer(status?.s))} free`}
          </button>
          {claim.state === "error" && claim.note && (
            <p className="mt-2" style={{ color: "var(--no)" }} data-testid="sell-fee-error">
              {claim.note}
            </p>
          )}
        </>
      )}
    </div>
  );
}
