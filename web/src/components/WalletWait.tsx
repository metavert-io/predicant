import { CircleNotch } from "@phosphor-icons/react";
import { useEffect, useState, useSyncExternalStore } from "react";
import { currentWait, subscribeWait } from "../lib/walletwait";

/** A wallet that answers at once needs no notice: it shows after this long. */
export const NOTICE_AFTER_MS = 6_000;

/**
 * While a wallet has been asked and hasn't answered for a few seconds: where to
 * look for its window, that nothing has been sent, and a way to stop waiting.
 * Without it a request the visitor never saw leaves every button on "Waiting…"
 * until the page is reloaded.
 */
export function WalletWaitNotice() {
  const wait = useSyncExternalStore(subscribeWait, currentWait, () => null);
  const [late, setLate] = useState(false);
  useEffect(() => {
    setLate(false);
    if (!wait) return;
    const t = setTimeout(() => setLate(true), Math.max(0, wait.since + NOTICE_AFTER_MS - Date.now()));
    return () => clearTimeout(t);
  }, [wait]);
  if (!wait || !late) return null;
  const name = wait.wallet ?? "your wallet";
  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-4 z-[60] flex justify-center px-4">
      <div className="card pointer-events-auto flex w-[min(560px,100%)] items-start gap-3 p-4 shadow-xl" style={{ background: "var(--raised)", borderColor: "color-mix(in oklab, var(--p-accent) 55%, var(--line))" }} role="status" data-testid="wallet-wait">
        <CircleNotch size={20} className="mt-0.5 shrink-0 animate-spin" style={{ color: "var(--p-accent)" }} aria-hidden />
        <div className="min-w-0 flex-1">
          <p className="font-medium">Waiting for {name}</p>
          <p className="mt-1 text-[14px] leading-relaxed text-soft">
            Approve the request in {name}'s own window. If you can't see it, it may be behind this one: click the {name} icon in your browser's toolbar. Nothing has been sent yet.
          </p>
        </div>
        <button type="button" className="btn btn--secondary shrink-0" onClick={() => wait.cancel()} data-testid="wallet-wait-cancel">
          Cancel
        </button>
      </div>
    </div>
  );
}
