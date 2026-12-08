import { CaretRight, Check, CheckCircle, GearSix, Wallet } from "@phosphor-icons/react";
import { useWallet } from "@solana/wallet-adapter-react";
import { createContext, ReactNode, useCallback, useContext, useId, useMemo, useRef, useState } from "react";
import { config } from "../lib/config";
import { WAIT_CANCELLED } from "../lib/walletwait";
import { detectCluster, DEVNET_RPC, Guide, GUIDES, GuideWallet, guideWallet, readChoice, saveChoice, shouldShowGuide } from "../lib/walletnet";
import { CopyButton } from "./CodeBlock";
import { Modal } from "./Dialog";

interface NetworkGuideApi {
  /**
   * Before a transaction: show the guide if this wallet needs it, and resolve
   * once the visitor has answered it. True when the guide was shown (the
   * transaction's blockhash may be stale by then). Closing the guide without
   * an answer (Escape, a click outside) calls the transaction off: it rejects
   * with WAIT_CANCELLED, so a wallet still on mainnet isn't asked.
   */
  ensure(): Promise<boolean>;
  /** Open the guide for the connected wallet, if there is one for it. */
  show(): void;
  /** The connected wallet has a guide. */
  wallet: GuideWallet | null;
}

export const NetworkGuideContext = createContext<NetworkGuideApi | null>(null);

export function useNetworkGuide(): NetworkGuideApi | null {
  return useContext(NetworkGuideContext);
}

/** The standard wallet behind an adapter (`StandardWalletAdapter.wallet`), for Backpack's own connection. */
function standardWallet(adapter: unknown): unknown {
  return (adapter as { wallet?: unknown } | null)?.wallet ?? null;
}

/**
 * The devnet guide for wallets that block or warn about devnet transactions
 * while set to mainnet (see lib/walletnet.ts). Shown once before the first
 * transaction, until the visitor says the setting is on or asks to be
 * reminded later (remembered in this browser).
 */
export function NetworkGuideProvider({ children }: { children: ReactNode }) {
  const { wallet } = useWallet();
  const adapter = wallet?.adapter ?? null;
  const which = config.cluster === "devnet" && !config.mock ? guideWallet(adapter?.name) : null;
  const [open, setOpen] = useState<GuideWallet | null>(null);
  const pending = useRef<{ promise: Promise<boolean>; resolve: (v: boolean) => void; reject: (e: Error) => void } | null>(null);

  const finish = useCallback(() => {
    setOpen(null);
    pending.current?.resolve(true);
    pending.current = null;
  }, []);

  const dismiss = useCallback(() => {
    setOpen(null);
    pending.current?.reject(new Error(WAIT_CANCELLED));
    pending.current = null;
  }, []);

  const ensure = useCallback(async () => {
    if (!which) return false;
    if (pending.current) return pending.current.promise;
    const detected = await detectCluster(which, standardWallet(adapter));
    if (!shouldShowGuide(which, readChoice(which), detected)) return false;
    let resolve!: (v: boolean) => void;
    let reject!: (e: Error) => void;
    const promise = new Promise<boolean>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    pending.current = { promise, resolve, reject };
    setOpen(which);
    return promise;
  }, [which, adapter]);

  const show = useCallback(() => {
    if (which) setOpen(which);
  }, [which]);

  const api = useMemo(() => ({ ensure, show, wallet: which }), [ensure, show, which]);

  return (
    <NetworkGuideContext.Provider value={api}>
      {children}
      {open && (
        <NetworkGuideDialog
          guide={GUIDES[open]}
          recheck={open === "backpack" ? () => detectCluster("backpack", standardWallet(adapter)) : undefined}
          waiting={!!pending.current}
          onAnswer={(choice) => {
            saveChoice(open, choice);
            finish();
          }}
          onDismiss={dismiss}
        />
      )}
    </NetworkGuideContext.Provider>
  );
}

/** The guide itself (exported for tests). */
export function NetworkGuideDialog({
  guide,
  onAnswer,
  onDismiss,
  waiting,
  recheck,
}: {
  guide: Guide;
  onAnswer(choice: "on" | "later"): void;
  /** Closed without an answer (Escape, a click outside). Default: the same as "Remind me later". */
  onDismiss?(): void;
  /** A transaction is waiting for the answer. */
  waiting?: boolean;
  /** Backpack: read its cluster again before accepting "I've turned it on". */
  recheck?: () => Promise<"devnet" | "other" | null>;
}) {
  const headId = useId();
  const primary = useRef<HTMLButtonElement>(null);
  const [still, setStill] = useState(false);
  const [checking, setChecking] = useState(false);

  async function turnedOn() {
    if (recheck) {
      setChecking(true);
      const now = await recheck();
      setChecking(false);
      if (now === "other") {
        setStill(true);
        return;
      }
    }
    onAnswer("on");
  }

  return (
    <Modal open onClose={() => (onDismiss ? onDismiss() : onAnswer("later"))} labelledBy={headId} initialFocus={primary} className="max-h-[calc(100dvh-2rem)] max-w-2xl overflow-y-auto p-6 sm:p-7">
      <div data-testid="network-guide" data-wallet={guide.wallet}>
        <p className="label">Before your first transaction</p>
        <h2 id={headId} className="mt-1 text-[26px] leading-tight">
          Put {guide.name} on devnet
        </h2>
        <p className="mt-3 text-[16px] leading-relaxed text-soft">{guide.why}</p>

        <div className="mt-5 grid gap-5 sm:grid-cols-[1fr_15rem] sm:items-start">
          <ol className="grid gap-3">
            {guide.steps.map((s, i) => (
              <li key={s.label} className="flex gap-3">
                <span className="num grid h-7 w-7 shrink-0 place-items-center rounded-full border border-line text-[13px] text-soft" aria-hidden>
                  {i + 1}
                </span>
                <span className="min-w-0 pt-0.5 text-[15px] leading-relaxed">
                  <strong className="font-medium text-ink">{s.label}</strong>
                  {s.note && <span className="text-soft"> {s.note}</span>}
                </span>
              </li>
            ))}
            {guide.wallet === "backpack" && (
              <li className="ml-10 flex items-center justify-between gap-2 rounded-md border border-line pl-3">
                <code className="num min-w-0 truncate text-[14px]">{DEVNET_RPC}</code>
                <CopyButton text={DEVNET_RPC} label="the devnet RPC address" />
              </li>
            )}
          </ol>
          <SettingsPath guide={guide} />
        </div>

        <p className="mt-5 flex items-start gap-2 text-[14px] leading-relaxed text-soft">
          <CheckCircle size={18} weight="fill" className="mt-0.5 shrink-0" style={{ color: "var(--yes)" }} aria-hidden />
          <span>{guide.done}</span>
        </p>
        {waiting && (
          <p className="mt-3 text-[14px] leading-relaxed text-soft" data-testid="network-guide-waiting">
            Your transaction is waiting here and nothing has been sent. Come back to this page when the setting is on: {guide.name} then asks you to approve it in a window of its own.
          </p>
        )}
        {still && (
          <p className="mt-3 text-[14px] leading-relaxed" style={{ color: "var(--no)" }} role="status" data-testid="network-guide-still">
            {guide.name} still reports mainnet. Check that the custom RPC address is saved, then try again.
          </p>
        )}

        <div className="mt-6 flex flex-wrap items-center justify-end gap-3">
          <button type="button" className="btn btn--secondary max-sm:h-11 max-sm:flex-1" onClick={() => onAnswer("later")} data-testid="network-guide-later">
            Remind me later
          </button>
          <button ref={primary} type="button" className="btn btn--primary max-sm:h-11 max-sm:flex-1" disabled={checking} onClick={turnedOn} data-testid="network-guide-on">
            {checking ? "Checking…" : "I've turned it on"}
          </button>
        </div>
      </div>
    </Modal>
  );
}

/**
 * An illustration of the path through the wallet's settings, drawn with the
 * app's own parts (not the wallet's artwork): one row per step, the setting
 * itself switched on or ticked.
 */
function SettingsPath({ guide }: { guide: Guide }) {
  return (
    <div className="card overflow-hidden max-sm:hidden" aria-hidden style={{ background: "var(--p-bg)" }}>
      <div className="flex items-center gap-2 border-b border-line px-3 py-2.5 text-[13px] text-muted">
        <Wallet size={16} aria-hidden />
        <span className="truncate">{guide.name}</span>
        <GearSix size={15} className="ml-auto" aria-hidden />
      </div>
      <ul className="grid gap-1.5 p-2.5">
        {guide.steps.map((s, i) => (
          <li
            key={s.label}
            className="flex items-center gap-2 rounded-md border px-2.5 py-2 text-[13px]"
            style={{
              marginLeft: `${Math.min(i, 3) * 6}px`,
              borderColor: s.mark ? "color-mix(in oklab, var(--p-accent) 55%, var(--line))" : "var(--line)",
              background: s.mark ? "color-mix(in oklab, var(--p-accent) 10%, var(--p-surface))" : "var(--p-surface)",
            }}
          >
            <span className="min-w-0 truncate">{s.label}</span>
            {s.mark === "switch" ? (
              <Switch />
            ) : s.mark === "check" ? (
              <Check size={14} weight="bold" className="ml-auto shrink-0" style={{ color: "var(--p-accent)" }} aria-hidden />
            ) : (
              <CaretRight size={13} className="ml-auto shrink-0 text-muted" aria-hidden />
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

function Switch() {
  return (
    <span className="ml-auto inline-flex h-4 w-7 shrink-0 items-center rounded-full p-0.5" style={{ background: "var(--p-accent)" }}>
      <span className="ml-auto h-3 w-3 rounded-full" style={{ background: "var(--p-accent-ink)" }} />
    </span>
  );
}
