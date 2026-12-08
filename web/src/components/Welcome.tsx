import { ArrowSquareOut, CheckCircle, Drop, ListChecks } from "@phosphor-icons/react";
import { useEffect, useId, useRef, useState } from "react";
import { Link } from "react-router";
import { useBalances } from "../lib/balances";
import { CASH, HAS_FAUCET, SOL_FAUCET_URL } from "../lib/cash";
import { config } from "../lib/config";
import { useData } from "../lib/data";
import { claimLabel, claimToast, claimWaitSecs, solCovers, SolOffer, solOffer, solText, waitText } from "../lib/faucet";
import { solAmount } from "../lib/format";
import type { FaucetClaim, FaucetStatus } from "../lib/types";
import { openChecklist } from "../lib/onboarding";
import { useActor } from "../lib/wallet";
import { Modal } from "./Dialog";
import { WalletNetworkHint } from "./WalletNetworkHint";

const SEEN_KEY = "predicant.seenWallets";
const CASH_PER_CLAIM = 100_000_000;

function seenWallets(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(SEEN_KEY) ?? "[]");
    return Array.isArray(v) ? v : [];
  } catch {
    return [];
  }
}

function markSeen(address: string) {
  try {
    const list = seenWallets().filter((a) => a !== address);
    localStorage.setItem(SEEN_KEY, JSON.stringify([...list, address].slice(-50)));
  } catch {
    /* storage blocked: the welcome may show again next visit */
  }
}

/** The first time this browser sees a wallet (off mainnet): thanks, devnet only, and one claim for pUSDC (and, the first time, SOL). */
export function WelcomeModal() {
  const actor = useActor();
  const [open, setOpen] = useState<string | null>(null);

  useEffect(() => {
    const a = actor.address;
    if (!HAS_FAUCET || config.mock || !a || actor.demo) return;
    if (seenWallets().includes(a)) return;
    markSeen(a);
    setOpen(a);
  }, [actor.address, actor.demo]);

  return open ? <WelcomeDialog owner={open} onClose={() => setOpen(null)} /> : null;
}

/** The modal itself (exported for tests). */
export function WelcomeDialog({ owner, onClose }: { owner: string; onClose(): void }) {
  const { faucet, faucetStatus } = useData();
  const { sol, reload } = useBalances();
  const [claim, setClaim] = useState<{ state: "idle" | "busy" | "done" | "error"; note?: string; res?: FaucetClaim }>({ state: "idle" });
  const [offer, setOffer] = useState<SolOffer>({ state: "none" });
  const [amount, setAmount] = useState(CASH_PER_CLAIM);
  // The faucet's answer for this wallet, and when it came (its clock decides when the next claim opens).
  // "loading" until it answers; "failed" when it couldn't say (the button is offered then).
  const [status, setStatus] = useState<{ state: "loading" | "failed" } | { state: "read"; s: FaucetStatus; at: number }>({ state: "loading" });
  const primary = useRef<HTMLButtonElement>(null);
  const headId = useId();

  // The faucet's terms for this wallet: whether its first claim brings SOL too.
  useEffect(() => {
    if (!faucetStatus) return;
    let alive = true;
    faucetStatus(owner)
      .then((s) => {
        if (!alive) return;
        setOffer(solOffer(s));
        setAmount(s.amount);
        setStatus({ state: "read", s, at: Math.floor(Date.now() / 1000) });
      })
      .catch(() => alive && setStatus({ state: "failed" }));
    return () => {
      alive = false;
    };
  }, [faucetStatus, owner]);

  async function getCash() {
    if (!faucet) return;
    setClaim({ state: "busy" });
    try {
      const res = await faucet(owner);
      setClaim({ state: "done", res });
      reload();
    } catch (e) {
      setClaim({ state: "error", note: e instanceof Error ? e.message : String(e) });
    }
  }

  const sent = claim.res ? claimToast(claim.res, amount) : null;
  // A wallet that claimed recently can't claim again yet: say when instead of offering a button that fails.
  const wait = status.state === "read" ? claimWaitSecs(status.s, Math.floor(Date.now() / 1000), status.at) : 0;
  const checking = !!faucetStatus && status.state === "loading";
  const solSent = (claim.res?.sol_sent ?? 0) > 0;

  return (
    <Modal open onClose={onClose} labelledBy={headId} initialFocus={primary} className="max-h-[calc(100dvh-2rem)] max-w-lg overflow-y-auto p-6 sm:p-7">
      <h2 id={headId} className="text-[26px] leading-tight">
        Thanks for trying Predicant
      </h2>
      <p className="mt-3 text-[16px] leading-relaxed text-soft">
        This is a hackathon build running on <strong className="text-ink">Solana devnet only</strong>. Nothing here has any value: {CASH}, the test dollar every market
        trades in, and devnet SOL are play money that can't be cashed out or moved to mainnet.
      </p>

      <div className="mt-5 grid gap-3">
        <div className="rounded-md border border-line p-4">
          <p className="font-medium">1. Put your wallet on devnet</p>
          <WalletNetworkHint className="mt-1 !text-[14px]" />
        </div>
        <div className="rounded-md border border-line p-4">
          <p className="font-medium">{offer.state === "available" ? `2. Get ${CASH} to trade with, and SOL for fees` : `2. Get ${CASH} to trade with`}</p>
          {claim.state === "done" && sent ? (
            <>
              <p className="mt-2 flex items-center gap-2 text-[15px]" style={{ color: "var(--yes)" }} data-testid="welcome-sent">
                <CheckCircle size={18} weight="fill" aria-hidden /> {sent.title.replace(/ sent$/, "")} {solSent ? "are" : "is"} on the way to your wallet.
              </p>
            </>
          ) : faucet && wait > 0 ? (
            <p className="mt-2 text-[14px] text-soft" data-testid="welcome-wait">
              This wallet has claimed {CASH} recently. Its next claim opens in {waitText(wait)}, on the{" "}
              <Link to="/faucet" className="link" onClick={onClose}>
                Faucet page
              </Link>
              .
            </p>
          ) : faucet ? (
            <>
              {offer.state === "available" && <p className="mt-1 text-[14px] text-soft">{solCovers(offer.lamports)}</p>}
              <button
                ref={primary}
                type="button"
                className="btn btn--primary btn--sm mt-3 max-sm:h-11"
                disabled={claim.state === "busy" || checking}
                onClick={getCash}
                data-testid="welcome-claim"
              >
                <Drop size={16} aria-hidden /> {claim.state === "busy" ? "Sending…" : checking ? "Checking the faucet…" : claimLabel(amount, offer)}
              </button>
              {claim.state === "error" && <p className="mt-2 text-[14px] text-soft">The faucet didn't send: {claim.note}</p>}
            </>
          ) : (
            <p className="mt-2 text-[14px] text-soft">
              The faucet isn't reachable right now; try the{" "}
              <Link to="/faucet" className="link" onClick={onClose}>
                Faucet page
              </Link>{" "}
              in a minute.
            </p>
          )}
        </div>
        {offer.state !== "available" && (
          <div className="rounded-md border border-line p-4">
            <p className="font-medium">3. Devnet SOL for network fees</p>
            <p className="mt-1 text-[14px] text-soft">
              {solSent
                ? `The ${solText(claim.res!.sol_sent!)} SOL from your claim covers your first market and orders.`
                : sol === null
                  ? "Every order is a Solana transaction with a tiny fee."
                  : sol === 0
                    ? "Your wallet has none yet, and every order needs a tiny fee in SOL."
                    : `You have ${solAmount(sol)} devnet SOL, which is plenty to start.`}
              {offer.state === "unavailable" && offer.note && !solSent && ` This faucet can't send you SOL: ${offer.note}`}
            </p>
            <a className="link mt-2 inline-flex items-center gap-1 text-[15px]" href={SOL_FAUCET_URL} target="_blank" rel="noopener noreferrer">
              Get devnet SOL at faucet.solana.com <ArrowSquareOut size={14} aria-hidden />
            </a>
          </div>
        )}
      </div>

      <p className="mt-5 text-[14px] text-soft" data-testid="welcome-try">
        Then try it: take a position in the five-minute market, watch the program settle it, mint a badge and create a market of your own. The
        checklist in the header keeps track.
      </p>

      <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
        <Link to="/faucet" className="link text-[14px]" onClick={onClose}>
          Faucet page
        </Link>
        <button
          ref={claim.state === "done" || !faucet || wait > 0 ? primary : undefined}
          type="button"
          className="btn btn--secondary"
          data-testid="welcome-next"
          onClick={() => {
            onClose();
            openChecklist();
          }}
        >
          <ListChecks size={16} aria-hidden /> What to try next
        </button>
      </div>
    </Modal>
  );
}
