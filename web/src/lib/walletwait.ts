/**
 * The wait for a wallet's answer. A wallet asks in a window of its own, which
 * can open behind the browser or be left unanswered (measured with Phantom
 * 26.44: a request left open keeps the page waiting for good, and nothing says
 * so). While a request is out the app knows it, so it can say where to look
 * and offer a way out (components/WalletWait.tsx).
 *
 * Cancelling only stops the wait: a signature that arrives afterwards is
 * dropped, never sent.
 */

/** The error a cancelled wait ends with. */
export const WAIT_CANCELLED = "Cancelled: nothing was sent.";

export const isCancelled = (e: unknown): boolean => (e instanceof Error ? e.message : String(e)) === WAIT_CANCELLED;

export interface WalletWait {
  /** Date.now() when the wallet was asked. */
  since: number;
  /** The wallet's name, when known. */
  wallet: string | null;
  cancel(): void;
}

let current: WalletWait | null = null;
const listeners = new Set<() => void>();

function set(w: WalletWait | null): void {
  current = w;
  for (const l of listeners) l();
}

export function subscribeWait(l: () => void): () => void {
  listeners.add(l);
  return () => void listeners.delete(l);
}

export const currentWait = (): WalletWait | null => current;

/** Ask the wallet; the wait shows as `currentWait()` until it answers or is cancelled. */
export async function askWallet<T>(wallet: string | null, ask: () => Promise<T>, now: () => number = Date.now): Promise<T> {
  let cancel!: () => void;
  const cancelled = new Promise<never>((_, reject) => (cancel = () => reject(new Error(WAIT_CANCELLED))));
  cancelled.catch(() => undefined);
  const mine: WalletWait = { since: now(), wallet, cancel };
  set(mine);
  try {
    const answer = ask();
    // After a cancel the wallet's late answer (or refusal) has nobody waiting for it.
    answer.catch(() => undefined);
    return await Promise.race([answer, cancelled]);
  } finally {
    if (current === mine) set(null);
  }
}
