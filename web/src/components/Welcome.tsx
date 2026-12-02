import { ArrowSquareOut, CheckCircle, Drop } from "@phosphor-icons/react";
import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { useBalances } from "../lib/balances";
import { CASH, HAS_FAUCET, SOL_FAUCET_URL } from "../lib/cash";
import { config } from "../lib/config";
import { useData } from "../lib/data";
import { solAmount } from "../lib/format";
import { useActor } from "../lib/wallet";
import { WalletNetworkHint } from "./WalletNetworkHint";

const SEEN_KEY = "predicant.seenWallets";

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

/** The first time this browser sees a wallet (off mainnet): thanks, devnet only, and the two faucets. */
export function WelcomeModal() {
  const actor = useActor();
  const { faucet } = useData();
  const { sol, reload } = useBalances();
  const [open, setOpen] = useState<string | null>(null);
  const [claim, setClaim] = useState<{ state: "idle" | "busy" | "done" | "error"; note?: string }>({ state: "idle" });
  const primary = useRef<HTMLButtonElement>(null);
  const lastFocus = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const a = actor.address;
    if (!HAS_FAUCET || config.mock || !a || actor.demo) return;
    if (seenWallets().includes(a)) return;
    markSeen(a);
    lastFocus.current = document.activeElement as HTMLElement | null;
    setClaim({ state: "idle" });
    setOpen(a);
  }, [actor.address, actor.demo]);

  useEffect(() => {
    if (!open) return;
    primary.current?.focus();
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && close();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  function close() {
    setOpen(null);
    lastFocus.current?.focus?.();
  }

  if (!open) return null;

  async function getCash() {
    if (!faucet || !open) return;
    setClaim({ state: "busy" });
    try {
      await faucet(open);
      setClaim({ state: "done" });
      reload();
    } catch (e) {
      setClaim({ state: "error", note: e instanceof Error ? e.message : String(e) });
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-end justify-center bg-black/60 p-4 sm:items-center" onClick={close}>
      <div role="dialog" aria-modal="true" aria-labelledby="welcome-title" className="card w-full max-w-lg p-6 shadow-2xl sm:p-7" onClick={(e) => e.stopPropagation()}>
        <h2 id="welcome-title" className="text-[26px] leading-tight">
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
            <p className="font-medium">2. Get {CASH} to trade with</p>
            {claim.state === "done" ? (
              <p className="mt-2 flex items-center gap-2 text-[15px]" style={{ color: "var(--yes)" }}>
                <CheckCircle size={18} weight="fill" aria-hidden /> 100 {CASH} is on its way to your wallet.
              </p>
            ) : faucet ? (
              <>
                <button ref={primary} type="button" className="btn btn--primary btn--sm mt-3" disabled={claim.state === "busy"} onClick={getCash}>
                  <Drop size={16} aria-hidden /> {claim.state === "busy" ? "Sending…" : `Get 100 ${CASH}`}
                </button>
                {claim.state === "error" && <p className="mt-2 text-[14px] text-soft">The faucet didn't send: {claim.note}</p>}
              </>
            ) : (
              <p className="mt-2 text-[14px] text-soft">
                The faucet isn't reachable right now; try the{" "}
                <Link to="/faucet" className="link" onClick={close}>
                  Faucet page
                </Link>{" "}
                in a minute.
              </p>
            )}
          </div>
          <div className="rounded-md border border-line p-4">
            <p className="font-medium">3. Devnet SOL for network fees</p>
            <p className="mt-1 text-[14px] text-soft">
              {sol === null ? "Every order is a Solana transaction with a tiny fee." : sol === 0 ? "Your wallet has none yet, and every order needs a tiny fee in SOL." : `You have ${solAmount(sol)} devnet SOL, which is plenty to start.`}
            </p>
            <a className="link mt-2 inline-flex items-center gap-1 text-[15px]" href={SOL_FAUCET_URL} target="_blank" rel="noopener noreferrer">
              Get devnet SOL at faucet.solana.com <ArrowSquareOut size={14} aria-hidden />
            </a>
          </div>
        </div>

        <div className="mt-6 flex flex-wrap items-center justify-between gap-3">
          <Link to="/faucet" className="link text-[14px]" onClick={close}>
            Faucet page
          </Link>
          <button ref={claim.state === "done" || !faucet ? primary : undefined} type="button" className="btn btn--secondary" onClick={close}>
            Start exploring
          </button>
        </div>
      </div>
    </div>
  );
}
