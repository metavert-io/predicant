import { ArrowSquareOut, CheckCircle, Coins, Copy, Drop, GasPump, Wallet } from "@phosphor-icons/react";
import { openChecklist } from "../lib/onboarding";
import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router";
import { useDialog } from "../components/Dialog";
import { useBalances } from "../lib/balances";
import { CASH, CASH_MINT, HAS_FAUCET, SOL_FAUCET_URL } from "../lib/cash";
import { explorerUrl } from "../lib/config";
import { useData } from "../lib/data";
import { claimLabel, claimToast, solCovers, solOffer, solText, waitText } from "../lib/faucet";
import { shortAddr, solAmount as sol, usd } from "../lib/format";
import type { FaucetStatus } from "../lib/types";
import { useActor } from "../lib/wallet";

const EXT = { target: "_blank", rel: "noopener noreferrer" } as const;

function useNow(): number {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    const t = setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => clearInterval(t);
  }, []);
  return now;
}

export function FaucetPage() {
  const actor = useActor();
  const { faucet, faucetStatus, gateway } = useData();
  const { sol: lamports, cash, reload } = useBalances();
  const { toast } = useDialog();
  const now = useNow();
  const [status, setStatus] = useState<FaucetStatus | null>(null);
  const [busy, setBusy] = useState(false);

  const loadStatus = useCallback(async () => {
    if (!actor.address || !faucetStatus) return setStatus(null);
    try {
      setStatus(await faucetStatus(actor.address));
    } catch {
      setStatus(null);
    }
  }, [actor.address, faucetStatus]);
  useEffect(() => void loadStatus(), [loadStatus]);

  const amount = status ? status.amount : 100_000_000;
  const hours = status ? status.every_secs / 3600 : 1;
  // The server's clock decides; this only counts down between reads.
  const skew = status ? status.now - Math.floor(Date.now() / 1000) : 0;
  const wait = status?.next_claim_at ? status.next_claim_at - (now + skew) : 0;
  const canClaim = !!faucet && !!actor.address && wait <= 0 && !busy;

  const offer = solOffer(status);

  async function claim() {
    if (!faucet || !actor.address) return;
    setBusy(true);
    try {
      const res = await faucet(actor.address);
      toast({ ...claimToast(res, amount), tone: "ok" });
      reload();
    } catch (e) {
      toast({ title: "The faucet didn't send", body: e instanceof Error ? e.message : String(e), tone: "error" });
    } finally {
      setBusy(false);
      void loadStatus();
    }
  }

  if (!HAS_FAUCET) {
    return (
      <div className="wrap max-w-[760px] py-16">
        <h1 className="text-[40px]">Faucet</h1>
        <p className="mt-4 text-soft">There is no faucet on mainnet. Markets here trade in real USDC.</p>
      </div>
    );
  }

  const noSol = lamports !== null && lamports === 0;
  const noCash = cash !== null && cash === 0;

  return (
    <div className="wrap max-w-[860px] py-14">
      <h1 className="flex items-center gap-3 text-[40px] leading-tight sm:text-[48px]">
        <Drop size={36} aria-hidden style={{ color: "var(--p-accent)" }} /> Faucet
      </h1>
      <p className="mt-4 max-w-[62ch] text-[17px] leading-relaxed text-soft">
        Trading on Predicant's devnet needs two things in your wallet: <strong className="text-ink">{CASH}</strong>, the test dollar every market here trades
        and pays out in, and a little <strong className="text-ink">devnet SOL</strong> for Solana's fees and the rent a new market or an open order locks. Neither has any
        value.{offer.state === "available" && " Your first claim here sends both."}
      </p>
      <p className="mt-3 text-[15px] text-soft" data-testid="faucet-next">
        New here? Once you have both,{" "}
        <button type="button" className="link" onClick={openChecklist}>
          open the Start here checklist
        </button>{" "}
        for what to try, starting with a market that settles in minutes.
      </p>

      {!actor.address ? (
        <div className="card mt-8 p-6">
          <p className="text-soft">Connect a wallet to see your balances and claim {CASH}.</p>
          <button type="button" className="btn btn--primary mt-4" onClick={actor.connect}>
            <Wallet size={18} aria-hidden /> Connect wallet
          </button>
        </div>
      ) : (
        <div className="mt-8 grid gap-5 md:grid-cols-2">
          <section className="card flex min-w-0 flex-col p-6" aria-labelledby="cash-h" style={noCash ? { borderColor: "var(--p-accent)" } : undefined}>
            <h2 id="cash-h" className="flex items-center gap-2 text-[22px]">
              <Coins size={22} aria-hidden /> {CASH}
            </h2>
            <p className="label mt-4">In your wallet</p>
            <p className="num mt-1 text-[32px]">{cash === null ? "…" : usd(cash)}</p>
            <p className="mt-3 text-[15px] leading-relaxed text-soft">
              {usd(amount, 6, 0)} {CASH} per claim, once every {hours === 1 ? "hour" : `${hours} hours`} per wallet. It's Predicant's own devnet token (
              <a className="link num" href={explorerUrl("address", CASH_MINT)} {...EXT}>
                {shortAddr(CASH_MINT)}
              </a>
              ), not Circle's devnet USDC.
              {offer.state === "available" && ` Your first claim also sends ${solText(offer.lamports)} devnet SOL.`}
            </p>
            <div className="mt-auto pt-5">
              {faucet ? (
                <button type="button" className="btn btn--primary btn--block" disabled={!canClaim} onClick={claim} data-testid="faucet-claim">
                  <Drop size={18} aria-hidden />
                  {busy ? "Sending…" : wait > 0 ? `Next claim in ${waitText(wait)}` : claimLabel(amount, offer)}
                </button>
              ) : (
                <p className="text-[15px] text-soft">
                  {gateway === "checking"
                    ? "Checking the faucet…"
                    : "The faucet runs on Predicant's gateway, which isn't reachable right now. Try again in a minute."}
                </p>
              )}
            </div>
          </section>

          <section className="card flex min-w-0 flex-col p-6" aria-labelledby="sol-h" style={noSol ? { borderColor: "var(--p-accent)" } : undefined}>
            <h2 id="sol-h" className="flex items-center gap-2 text-[22px]">
              <GasPump size={22} aria-hidden /> Devnet SOL
            </h2>
            <p className="label mt-4">In your wallet</p>
            <p className="num mt-1 text-[32px]">{lamports === null ? "…" : sol(lamports)}</p>
            {offer.state === "available" ? (
              <>
                <p className="mt-3 text-[15px] leading-relaxed text-soft" data-testid="sol-offer">
                  It comes with your first {CASH} claim, once per wallet. {solCovers(offer.lamports)}
                </p>
                <p className="mt-auto flex items-center gap-2 pt-5 text-[15px]" style={{ color: "var(--yes)" }}>
                  <CheckCircle size={18} weight="fill" aria-hidden /> Included in your next claim
                </p>
                <p className="mt-2 text-[13px] text-muted">
                  Need more later?{" "}
                  <a className="link" href={SOL_FAUCET_URL} {...EXT}>
                    Solana's devnet faucet
                  </a>{" "}
                  tops it up.
                </p>
              </>
            ) : (
              <>
                <p className="mt-3 text-[15px] leading-relaxed text-soft" data-testid="sol-copy">
                  {noSol
                    ? "You need some before you can trade: every order is a Solana transaction, and the network charges a small fee in SOL."
                    : "Pays Solana's network fees for your orders, claims and redemptions, and the rent a new market or an open order locks."}{" "}
                  {offer.state === "received"
                    ? `You've had this faucet's one-time ${solText(offer.lamports)} SOL; for more, use Solana's own devnet faucet.`
                    : offer.state === "unavailable"
                      ? `This faucet can't send you SOL${offer.note ? `: ${offer.note.replace(/\.$/, "")}` : ""}. Solana runs its own devnet faucet.`
                      : "Solana runs its own devnet faucet; this app can't send SOL."}
                </p>
                <div className="mt-auto pt-5">
                  <a className={`btn btn--block ${noSol ? "btn--primary" : "btn--secondary"}`} href={SOL_FAUCET_URL} {...EXT}>
                    Get devnet SOL<span className="max-sm:hidden"> at faucet.solana.com</span> <ArrowSquareOut size={16} aria-hidden />
                  </a>
                  <p className="mt-3 text-[13px] text-muted">There, choose devnet and paste your address:</p>
                  <div className="mt-1 flex items-center gap-2">
                    <code className="num min-w-0 flex-1 break-all text-[13px] text-soft">{actor.address}</code>
                    <button
                      type="button"
                      className="btn btn--secondary btn--sm shrink-0 max-sm:h-11"
                      onClick={async () => {
                        try {
                          await navigator.clipboard.writeText(actor.address!);
                          toast({ title: "Address copied", tone: "ok" });
                        } catch {
                          toast({ title: "Couldn't copy", body: "Select the address and copy it by hand.", tone: "error" });
                        }
                      }}
                    >
                      <Copy size={14} aria-hidden /> Copy
                    </button>
                  </div>
                </div>
              </>
            )}
          </section>
        </div>
      )}

      {actor.address && cash !== null && cash > 0 && lamports !== null && lamports > 0 && (
        <p className="mt-8 text-soft">
          You're set. <Link to="/" className="link">Pick a market</Link> and buy YES or NO.
        </p>
      )}
    </div>
  );
}
