/**
 * The connected wallet's badges, shared by the header's gift icon and the
 * Rewards page: read from the gateway (progress, what can be minted) or, with
 * no gateway, from Solana (what is held or burned). Minting checks the
 * gateway's transaction with checkClaimTx before the wallet sees it; burning
 * is built here. Both sign through the same path as every other action.
 */
import { createContext, ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { BadgeItem, BadgesView, buildClaim, burnTransaction, checkClaimTx, demoBadges, fetchBadges, readBadgesFromChain, stem, tierNumber } from "./badges";
import { config } from "./config";
import { useData } from "./data";
import { SendProgress, signAndSend, TxTiming } from "./send";
import { useActor } from "./wallet";

interface BadgesApi {
  view: BadgesView | null;
  loading: boolean;
  error: string | null;
  reload(): void;
  /** Mint a claimable badge. Throws with a plain sentence when anything is off. */
  mint(b: BadgeItem, onProgress: (p: SendProgress) => void): Promise<TxTiming[]>;
  /** Burn a held badge and close its account. */
  burn(b: BadgeItem, onProgress: (p: SendProgress) => void): Promise<TxTiming[]>;
}

const Ctx = createContext<BadgesApi | null>(null);
const EVERY_MS = 60_000;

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
  const [demoBurned, setDemoBurned] = useState<Set<string>>(() => new Set());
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
    const t = setInterval(() => void load(), EVERY_MS);
    return () => clearInterval(t);
  }, [owner, load]);

  const reload = useCallback(() => {
    void load();
    // A just-sent transaction can take a few seconds to show up.
    setTimeout(() => void load(), 3_000);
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
      const timings = await signAndSend(chain.connection, actor.signer, [tx], onProgress);
      reload();
      return timings;
    },
    [owner, actor.signer, demo, chain, reload],
  );

  const burn = useCallback<BadgesApi["burn"]>(
    async (b, onProgress) => {
      if (!owner || !actor.signer) throw new Error("Connect a wallet first.");
      if (demo) {
        const timings = await simulate(onProgress);
        const key = stem(b.slug, b.tier);
        setDemoHeld((s) => {
          const n = new Set(s);
          n.delete(key);
          return n;
        });
        setDemoBurned((s) => new Set(s).add(key));
        return timings;
      }
      const timings = await signAndSend(chain.connection, actor.signer, [burnTransaction(owner, b.id, tierNumber(b.tier))], onProgress);
      reload();
      return timings;
    },
    [owner, actor.signer, demo, chain, reload],
  );

  const value = useMemo<BadgesApi>(() => {
    const mineNow = state.owner === owner && !!owner;
    return { view: mineNow ? state.view : null, loading: mineNow ? state.loading : !!owner, error: mineNow ? state.error : null, reload, mint, burn };
  }, [state, owner, reload, mint, burn]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useBadges(): BadgesApi {
  const c = useContext(Ctx);
  if (!c) throw new Error("useBadges must be used inside BadgesProvider");
  return c;
}
