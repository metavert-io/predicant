/**
 * The connected wallet's badges, shared by the header's gift icon and the
 * Rewards page: read from the gateway (progress, what can be minted) or, with
 * no gateway, from Solana (what is held or burned). Minting checks the
 * gateway's transaction with checkClaimTx before the wallet sees it, then signs
 * through the same path as every other action. There is no burn here on
 * purpose: a holder who doesn't want a badge burns it in their own wallet.
 */
import { createContext, ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { BadgeItem, BadgesView, buildClaim, checkClaimTx, demoBadges, fetchBadges, readBadgesFromChain, stem, tierNumber } from "./badges";
import { config } from "./config";
import { useData } from "./data";
import { NOT_LANDED, SendProgress, signAndSend, TxTiming } from "./send";
import { useActor } from "./wallet";
import { pollVisible } from "./visible";

/** A mint sent and not yet seen in the wallet: its transaction and when it was sent. */
export interface PendingMint {
  signature: string;
  at: number;
}

interface BadgesApi {
  view: BadgesView | null;
  loading: boolean;
  error: string | null;
  /** Mints sent from this browser and not yet showing as held, by badge (`stem`). */
  pending: Record<string, PendingMint>;
  reload(): void;
  /**
   * Read the badges again now (at most once a second): the Rewards page calls it
   * as it opens and the header's gift when it's clicked, so a badge just earned
   * shows at once instead of at the next minute's poll.
   */
  refresh(): void;
  /** Mint a claimable badge. Throws with a plain sentence when anything is off. */
  mint(b: BadgeItem, onProgress: (p: SendProgress) => void): Promise<TxTiming[]>;
}

const Ctx = createContext<BadgesApi | null>(null);
const EVERY_MS = 60_000;
/** A sent mint is shown as in progress for at most this long without proof it landed. */
const PENDING_FOR_MS = 10 * 60_000;
/** After this long a transaction the chain has never heard of won't land (its blockhash has expired). */
const UNSEEN_AFTER_MS = 3 * 60_000;

const pendingKey = (owner: string) => `predicant.badgeMints.${owner}`;

function loadPending(owner: string | null): Record<string, PendingMint> {
  if (!owner) return {};
  try {
    const raw = JSON.parse(localStorage.getItem(pendingKey(owner)) ?? "{}") as Record<string, PendingMint>;
    const now = Date.now();
    return Object.fromEntries(Object.entries(raw).filter(([, p]) => typeof p?.signature === "string" && now - p.at < PENDING_FOR_MS));
  } catch {
    return {};
  }
}

function savePending(owner: string, p: Record<string, PendingMint>): void {
  try {
    if (Object.keys(p).length) localStorage.setItem(pendingKey(owner), JSON.stringify(p));
    else localStorage.removeItem(pendingKey(owner));
  } catch {
    /* storage unavailable: pending marks last for this page only */
  }
}

/** Demo mode: no network, simulated timings (labelled as such by the finality timer). */
async function simulate(onProgress: (p: SendProgress) => void): Promise<TxTiming[]> {
  const t: TxTiming = { signature: "demo", sentAt: performance.now() };
  const tick = (phase: SendProgress["phase"]) => onProgress({ phase, index: 0, total: 1, timings: [{ ...t }], simulated: true });
  tick("signing");
  await new Promise((r) => setTimeout(r, 400));
  t.sentAt = performance.now();
  tick("sending");
  await new Promise((r) => setTimeout(r, 160));
  t.processedMs = performance.now() - t.sentAt;
  t.confirmedMs = t.processedMs + 240;
  t.finalizedMs = t.confirmedMs + 900;
  tick("done");
  return [t];
}

export function BadgesProvider({ children }: { children: ReactNode }) {
  const { chain, kind, gateway } = useData();
  const actor = useActor();
  const owner = actor.address;
  const demo = config.mock || kind === "mock";
  const useGateway = !demo && !!config.gatewayUrl && gateway !== "down" && gateway !== "none";
  const [state, setState] = useState<{ owner: string | null; view: BadgesView | null; error: string | null; loading: boolean }>({ owner: null, view: null, error: null, loading: false });
  const [demoHeld, setDemoHeld] = useState<Set<string>>(() => new Set(["called-it"]));
  const [demoBurned] = useState<Set<string>>(() => new Set());
  const [pending, setPendingState] = useState<Record<string, PendingMint>>(() => loadPending(owner));
  const setPending = useCallback(
    (f: (p: Record<string, PendingMint>) => Record<string, PendingMint>) => {
      setPendingState((p) => {
        const next = f(p);
        if (owner) savePending(owner, next);
        return next;
      });
    },
    [owner],
  );
  useEffect(() => setPendingState(loadPending(owner)), [owner]);
  const seq = useRef(0);

  const load = useCallback(async () => {
    if (!owner) return;
    const mine = ++seq.current;
    setState((s) => ({ ...s, loading: true }));
    try {
      let view: BadgesView;
      if (demo) view = demoBadges(owner, demoHeld, demoBurned);
      else if (useGateway) view = await fetchBadges(config.gatewayUrl!, owner).catch(() => readBadgesFromChain(chain.connection, owner));
      else view = await readBadgesFromChain(chain.connection, owner);
      if (mine === seq.current) setState({ owner, view, error: null, loading: false });
    } catch (e) {
      if (mine === seq.current) setState((s) => ({ ...s, owner, error: e instanceof Error ? e.message : String(e), loading: false }));
    }
  }, [owner, demo, useGateway, chain, demoHeld, demoBurned]);

  useEffect(() => {
    if (!owner) return;
    void load();
    const stopPoll = pollVisible(() => void load(), EVERY_MS);
    return () => stopPoll();
  }, [owner, load]);

  const reload = useCallback(() => {
    void load();
    // A just-sent transaction can take a few seconds to show up.
    setTimeout(() => void load(), 3_000);
  }, [load]);

  // Opening Rewards from the gift both clicks and mounts the page: one read is enough.
  const lastRefresh = useRef(0);
  const refresh = useCallback(() => {
    if (Date.now() - lastRefresh.current < 1_000) return;
    lastRefresh.current = Date.now();
    void load();
  }, [load]);

  const mint = useCallback<BadgesApi["mint"]>(
    async (b, onProgress) => {
      if (!owner || !actor.signer) throw new Error("Connect a wallet first.");
      if (demo) {
        const timings = await simulate(onProgress);
        setDemoHeld((s) => new Set(s).add(stem(b.slug, b.tier)));
        return timings;
      }
      if (!config.gatewayUrl) throw new Error("Minting needs a gateway to vouch for your progress, and this build has none.");
      const built = await buildClaim(config.gatewayUrl, owner, b.slug, b.tier);
      // Refuse anything but the claim the person clicked, paid by their own wallet.
      const tx = checkClaimTx(built.transaction, owner, b.id, tierNumber(b.tier));
      const key = stem(b.slug, b.tier);
      // Once it's sent, show it as on its way (even across a reload) until the wallet holds it.
      const timings = await signAndSend(chain.connection, actor.signer, [tx], (p) => {
        const sig = p.timings[0]?.signature;
        if (sig && !p.timings[0]?.error) setPending((all) => (all[key]?.signature === sig ? all : { ...all, [key]: { signature: sig, at: Date.now() } }));
        // Its blockhash expired before any copy landed: nothing is on its way any more.
        if (sig && p.timings[0]?.error === NOT_LANDED) setPending((all) => Object.fromEntries(Object.entries(all).filter(([k]) => k !== key)));
        onProgress(p);
      }, { telemetry: "badge" });
      reload();
      return timings;
    },
    [owner, actor.signer, demo, chain, reload, setPending],
  );

  // A pending mint ends when the badge shows as held, when the chain says it failed,
  // when the chain has never heard of it after its blockhash expired, or after a while.
  useEffect(() => {
    const keys = Object.keys(pending);
    if (!keys.length || demo) return;
    const held = new Set((state.view?.badges ?? []).filter((x) => x.state !== "claimable").map((x) => stem(x.slug, x.tier)));
    const done = keys.filter((k) => held.has(k) || Date.now() - pending[k].at > PENDING_FOR_MS);
    if (done.length) {
      setPending((all) => Object.fromEntries(Object.entries(all).filter(([k]) => !done.includes(k))));
      return;
    }
    let live = true;
    void chain.connection
      .getSignatureStatuses(keys.map((k) => pending[k].signature), { searchTransactionHistory: true })
      .then((r) => {
        if (!live) return;
        const gone = keys.filter((k, i) => {
          const s = r.value[i];
          return (s && s.err) || (!s && Date.now() - pending[k].at > UNSEEN_AFTER_MS);
        });
        if (gone.length) setPending((all) => Object.fromEntries(Object.entries(all).filter(([k]) => !gone.includes(k))));
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [pending, state.view, demo, chain, setPending]);

  const value = useMemo<BadgesApi>(() => {
    const mineNow = state.owner === owner && !!owner;
    return { view: mineNow ? state.view : null, loading: mineNow ? state.loading : !!owner, error: mineNow ? state.error : null, pending: mineNow ? pending : {}, reload, refresh, mint };
  }, [state, owner, reload, refresh, mint, pending]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useBadges(): BadgesApi {
  const c = useContext(Ctx);
  if (!c) throw new Error("useBadges must be used inside BadgesProvider");
  return c;
}

/** useBadges, read again as the component mounts (the Rewards page). */
export function useFreshBadges(): BadgesApi {
  const b = useBadges();
  const { refresh } = b;
  useEffect(() => refresh(), [refresh]);
  return b;
}
