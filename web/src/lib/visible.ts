/**
 * Polling that stops while the tab is hidden. A hidden tab can stay open for
 * days, and every poll it makes can cost the gateway an RPC call; so a tick that
 * falls while the tab is hidden is skipped, and one catch-up run happens when the
 * tab is shown again.
 */
export function isHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

/** Runs `fn` when the tab is shown again (returns the unsubscribe function). */
export function onShown(fn: () => void): () => void {
  if (typeof document === "undefined") return () => {};
  const h = () => {
    if (!isHidden()) fn();
  };
  document.addEventListener("visibilitychange", h);
  return () => document.removeEventListener("visibilitychange", h);
}

/** setInterval(fn, ms) that skips ticks while the tab is hidden and runs once when it comes back. Returns stop(). */
export function pollVisible(fn: () => void, ms: number): () => void {
  let missed = false;
  const t = setInterval(() => {
    if (isHidden()) missed = true;
    else fn();
  }, ms);
  const off = onShown(() => {
    if (missed) {
      missed = false;
      fn();
    }
  });
  return () => {
    clearInterval(t);
    off();
  };
}
