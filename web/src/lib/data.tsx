/**
 * The unified data source. Pages call `useData()` and never know whether the
 * answer came from a gateway, straight from Solana, or from the demo fixtures.
 *
 * - "auto" (default): the gateway while /v1/health answers (and while the
 *   first check is still out, so nothing reads Solana's public RPC before the
 *   gateway has had its say), Solana RPC otherwise. A failed gateway call flips to RPC at once and retries there,
 *   so killing the gateway mid-session never interrupts reading or trading.
 * - "gateway" / "chain": the visitor's manual choice (the toggle in the footer bar).
 */
import { createContext, ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { Transaction } from "@solana/web3.js";
import type { Action } from "./actions";
import { ChainSource } from "./chain";
import { config } from "./config";
import { GatewayError, gatewayHealth, GatewaySource } from "./gateway";
import { mockSource, MockSource } from "./mock";
import { hideUnlisted } from "./listing";
import { gatewayRelay, Relay } from "./relay";
import { SendProgress, setDefaultRelay, Signer, signAndSend, TxTiming } from "./send";
import { setTelemetryGateway, telemetryAction } from "./telemetry";
import type { DataSource, SourceKind } from "./source";
import type { FaucetClaim, FaucetStatus, HealthView, PnlView, TotalsView, WalletHistoryView, StreamMessage, TradesPage, TradesQuery, WalletBalances } from "./types";
import { isHidden, onShown, pollVisible } from "./visible";

export type Preference = "auto" | "gateway" | "chain";
export type GatewayState = "none" | "checking" | "up" | "down";

interface DataApi {
  source: DataSource;
  kind: SourceKind;
  preference: Preference;
  setPreference(p: Preference): void;
  gateway: GatewayState;
  health: HealthView | null;
  chain: ChainSource;
  /** Run a read against the active source, falling back to RPC when the gateway is unreachable. */
  read<T>(fn: (s: DataSource) => Promise<T>): Promise<T>;
  /** Build, sign, send and time an action's transactions. */
  submit(action: Action, signer: Signer, onProgress: (p: SendProgress) => void): Promise<{ timings: TxTiming[]; extra?: Record<string, unknown> }>;
  /** Sign and send transactions built here (not a protocol action, e.g. a plain SOL transfer). Simulated in demo mode. */
  sendBuilt(build: (chain: ChainSource) => Promise<Transaction[]>, signer: Signer, onProgress: (p: SendProgress) => void): Promise<{ timings: TxTiming[] }>;
  faucet: ((owner: string) => Promise<FaucetClaim>) | null;
  /** The faucet's terms and this wallet's next claim (null without a faucet). */
  faucetStatus: ((owner: string) => Promise<FaucetStatus>) | null;
  /** A wallet's gain or loss (needs the gateway's records; null without it). */
  pnl: ((owner: string) => Promise<PnlView>) | null;
  /** How a wallet has done over time (needs the gateway's records, or demo data; null otherwise). */
  walletHistory: ((owner: string) => Promise<WalletHistoryView>) | null;
  /** Open positions across every wallet and the money in the markets (needs the gateway's records, or demo data; null otherwise). */
  totals: (() => Promise<TotalsView>) | null;
  /** A wallet's SOL and pUSDC from the gateway (null when reading Solana directly or in the demo). */
  balances: ((owner: string) => Promise<WalletBalances>) | null;
  /** Recent trades on every market or one (needs the gateway's records, or demo data; null otherwise). */
  trades: ((q: TradesQuery) => Promise<TradesPage>) | null;
  /** Subscribe to live updates from whichever source is active. */
  onStream(cb: (m: StreamMessage) => void): () => void;
  /** Bumps whenever the source changes, so pages reload. */
  epoch: number;
  /** Best estimate of the current slot (refreshed from the source, extrapolated in between). */
  slotRef: React.RefObject<{ slot: number; at: number }>;
}

const Ctx = createContext<DataApi | null>(null);

/** Demo mode: no network. Timings are simulated and labelled as such on screen. `during` runs where the send would. */
async function simulateSend(onProgress: (p: SendProgress) => void, during?: () => void): Promise<TxTiming[]> {
  const t: TxTiming = { signature: "demo", sentAt: performance.now() };
  const tick = (phase: SendProgress["phase"]) => onProgress({ phase, index: 0, total: 1, timings: [{ ...t }], simulated: true });
  tick("signing");
  await new Promise((r) => setTimeout(r, 450));
  t.sentAt = performance.now();
  tick("sending");
  during?.();
  await new Promise((r) => setTimeout(r, 140));
  t.processedMs = performance.now() - t.sentAt;
  tick("confirming");
  await new Promise((r) => setTimeout(r, 260));
  t.confirmedMs = performance.now() - t.sentAt;
  tick("confirming");
  setTimeout(() => {
    t.finalizedMs = performance.now() - t.sentAt;
    tick("done");
  }, 900);
  return [t];
}

const PREF_KEY = "predicant.source";

function loadPref(): Preference {
  try {
    const v = localStorage.getItem(PREF_KEY);
    if (v === "gateway" || v === "chain" || v === "auto") return v;
  } catch {
    /* storage blocked */
  }
  return "auto";
}

export function DataProvider({ children }: { children: ReactNode }) {
  const chain = useMemo(() => new ChainSource(), []);
  const gatewaySrc = useMemo(() => (config.gatewayUrl ? new GatewaySource(config.gatewayUrl, chain) : null), [chain]);
  const mock = useMemo<MockSource | null>(() => (config.mock ? mockSource() : null), []);
  /** The gateway's transaction relay (send.ts falls back to the RPC when it's missing or unreachable). */
  const relay = useMemo<Relay | null>(() => (gatewaySrc && !mock ? gatewayRelay(gatewaySrc.base) : null), [gatewaySrc, mock]);

  const [preference, setPreferenceState] = useState<Preference>(loadPref);
  const [gateway, setGateway] = useState<GatewayState>(gatewaySrc ? "checking" : "none");
  const [health, setHealth] = useState<HealthView | null>(null);
  const [epoch, setEpoch] = useState(0);
  const slotRef = useRef({ slot: 0, at: 0 });
  const listeners = useRef(new Set<(m: StreamMessage) => void>());

  const setPreference = useCallback((p: Preference) => {
    setPreferenceState(p);
    try {
      localStorage.setItem(PREF_KEY, p);
    } catch {
      /* ignore */
    }
  }, []);

  // Health checks: every 4 s, and at once after a failure.
  const check = useCallback(async () => {
    if (!gatewaySrc) return;
    try {
      const h = await gatewayHealth(gatewaySrc.base);
      setHealth(h);
      setGateway(h.ok === false ? "down" : "up");
    } catch {
      setGateway("down");
    }
  }, [gatewaySrc]);
  useEffect(() => {
    if (!gatewaySrc || mock) return;
    void check();
    const stopPoll = pollVisible(check, 4000);
    return () => stopPoll();
  }, [check, gatewaySrc, mock]);

  // While the first health check is out, reads go to the gateway too: reading Solana
  // first (the old start-up) sent ~70 public RPC calls per market page, among them a
  // 60-call getTransaction batch, all 429-prone, before the gateway even answered.
  // A gateway that turns out to be down falls back below (read) and in the health check.
  const kind: SourceKind = mock
    ? "mock"
    : gatewaySrc && (preference === "gateway" || (preference === "auto" && (gateway === "up" || gateway === "checking")))
      ? "gateway"
      : "chain";
  const raw: DataSource = kind === "mock" ? mock! : kind === "gateway" ? gatewaySrc! : chain;
  // Lists leave out retired kinds, test markets and old INVALID ones (lib/listing.ts).
  const source = useMemo(() => hideUnlisted(raw), [raw]);

  // Sends made elsewhere (Donate, badges, agent budgets) use the relay too while the gateway is the source.
  useEffect(() => {
    setDefaultRelay(kind === "gateway" ? relay : null);
    return () => setDefaultRelay(null);
  }, [kind, relay]);

  // Failed sends and simulations are reported to the gateway only while it is the data source (never in the demo).
  useEffect(() => {
    setTelemetryGateway(kind === "gateway" && gatewaySrc ? gatewaySrc.base : null);
    return () => setTelemetryGateway(null);
  }, [kind, gatewaySrc]);

  const prevKind = useRef(kind);
  useEffect(() => {
    if (prevKind.current !== kind) {
      prevKind.current = kind;
      setEpoch((e) => e + 1);
    }
  }, [kind]);

  const read = useCallback(
    async <T,>(fn: (s: DataSource) => Promise<T>): Promise<T> => {
      try {
        return await fn(source);
      } catch (err) {
        if (source.kind === "gateway" && err instanceof GatewayError && err.unreachable) {
          setGateway("down");
          return fn(chain);
        }
        throw err;
      }
    },
    [source, chain],
  );

  // Live stream from the active source, fanned out to subscribers.
  useEffect(() => {
    const fan = (m: StreamMessage) => listeners.current.forEach((l) => l(m));
    if (source.kind === "gateway") {
      return (source as GatewaySource).subscribe(fan, (open) => {
        if (!open) void check();
      });
    }
    return source.subscribe(fan);
  }, [source, check]);

  // Slot clock.
  useEffect(() => {
    let alive = true;
    const refresh = async () => {
      try {
        const s = await read((src) => src.slot());
        if (alive) slotRef.current = { slot: s, at: Date.now() };
      } catch {
        /* keep extrapolating */
      }
    };
    void refresh();
    const stopPoll = pollVisible(refresh, kind === "mock" ? 2000 : 8000);
    return () => {
      alive = false;
      stopPoll();
    };
  }, [read, kind]);

  const submit = useCallback<DataApi["submit"]>(
    async (action, signer, onProgress) => {
      if (mock) {
        let extra: Record<string, unknown> | undefined;
        const timings = await simulateSend(onProgress, () => {
          extra = mock.execute(action).extra;
        });
        return { timings, extra };
      }
      let built;
      let gatewayAnswered = source.kind === "gateway";
      try {
        built = await source.build(action);
      } catch (err) {
        if (source.kind === "gateway" && err instanceof GatewayError && err.unreachable) {
          setGateway("down");
          gatewayAnswered = false;
          built = await chain.build(action);
        } else throw err;
      }
      // Send through the gateway's relay while it answers; straight to Solana otherwise.
      const timings = await signAndSend(chain.connection, signer, built.transactions, onProgress, { relay: gatewayAnswered ? relay : null, telemetry: telemetryAction(action.type) });
      return { timings, extra: built.extra };
    },
    [mock, source, chain, relay],
  );

  const sendBuilt = useCallback<DataApi["sendBuilt"]>(
    async (build, signer, onProgress) => {
      if (mock) return { timings: await simulateSend(onProgress) };
      const txs = await build(chain);
      return { timings: await signAndSend(chain.connection, signer, txs, onProgress, { telemetry: "other" }) };
    },
    [mock, chain],
  );

  const faucet = useMemo(() => {
    if (mock) return (owner: string) => mock.faucet(owner);
    if (gatewaySrc && gateway === "up") return (owner: string) => gatewaySrc.faucet(owner);
    return null;
  }, [mock, gatewaySrc, gateway]);

  const pnl = useMemo(() => (!mock && gatewaySrc && gateway === "up" ? (owner: string) => gatewaySrc.pnl(owner) : null), [mock, gatewaySrc, gateway]);
  const balances = useMemo(() => (!mock && kind === "gateway" && gatewaySrc ? (owner: string) => gatewaySrc.balances(owner) : null), [mock, gatewaySrc, kind]);

  const trades = useMemo(() => {
    if (mock) return (q: TradesQuery) => mock.trades(q);
    return kind === "gateway" && gatewaySrc ? (q: TradesQuery) => gatewaySrc.trades(q) : null;
  }, [mock, gatewaySrc, kind]);

  const walletHistory = useMemo(() => {
    if (mock) return (owner: string) => mock.walletHistory(owner);
    return gatewaySrc && gateway === "up" ? (owner: string) => gatewaySrc.walletHistory(owner) : null;
  }, [mock, gatewaySrc, gateway]);

  const totals = useMemo(() => {
    if (mock) return () => mock.totals();
    return gatewaySrc && gateway === "up" ? () => gatewaySrc.totals() : null;
  }, [mock, gatewaySrc, gateway]);

  const faucetStatus = useMemo(() => {
    if (mock) return (owner: string) => mock.faucetStatus(owner);
    if (gatewaySrc && gateway === "up") return (owner: string) => gatewaySrc.faucetStatus(owner);
    return null;
  }, [mock, gatewaySrc, gateway]);

  const onStream = useCallback((cb: (m: StreamMessage) => void) => {
    listeners.current.add(cb);
    return () => {
      listeners.current.delete(cb);
    };
  }, []);

  const api: DataApi = {
    source,
    kind,
    preference,
    setPreference,
    gateway,
    health,
    chain,
    read,
    submit,
    sendBuilt,
    faucet,
    faucetStatus,
    pnl,
    balances,
    trades,
    totals,
    walletHistory,
    onStream,
    epoch,
    slotRef,
  };
  return <Ctx.Provider value={api}>{children}</Ctx.Provider>;
}

export function useData(): DataApi {
  const c = useContext(Ctx);
  if (!c) throw new Error("useData must be used inside DataProvider");
  return c;
}

/** Estimated current slot, re-rendering every `everyMs`. */
export function useSlot(everyMs = 400): number {
  const { slotRef } = useData();
  const [, setTick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setTick((x) => x + 1), everyMs);
    return () => clearInterval(t);
  }, [everyMs]);
  const { slot, at } = slotRef.current;
  return slot ? slot + Math.floor((Date.now() - at) / 400) : 0;
}

/**
 * Load something from the active source, reload when the source changes, on a
 * timer, and when the stream reports a change to `market` (or anything when "*").
 */
export function useLoad<T>(
  fn: ((s: DataSource) => Promise<T>) | null,
  deps: unknown[],
  opts: { refreshMs?: number; market?: string } = {},
): { data: T | null; error: string | null; loading: boolean; reload: () => void } {
  const { read, epoch, onStream, kind } = useData();
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const seq = useRef(0);
  // A failed load (a 429, a dropped connection) keeps the last data and tries
  // again on its own: 1 s, 2 s, 4 s … up to 30 s, until one succeeds.
  const failures = useRef(0);
  const retry = useRef<ReturnType<typeof setTimeout> | null>(null);
  const reloadRef = useRef<() => void>(() => {});

  const reload = useCallback(() => {
    const f = fnRef.current;
    if (retry.current) {
      clearTimeout(retry.current);
      retry.current = null;
    }
    if (!f) {
      setLoading(false);
      return;
    }
    const my = ++seq.current;
    read(f)
      .then((d) => {
        if (my !== seq.current) return;
        failures.current = 0;
        setData(d);
        setError(null);
      })
      .catch((e: unknown) => {
        if (my !== seq.current) return;
        setError(e instanceof Error ? e.message : String(e));
        const wait = Math.min(30_000, 1000 * 2 ** failures.current++);
        retry.current = setTimeout(() => reloadRef.current(), wait);
      })
      .finally(() => {
        if (my === seq.current) setLoading(false);
      });
  }, [read]);
  reloadRef.current = reload;
  useEffect(
    () => () => {
      if (retry.current) clearTimeout(retry.current);
      seq.current++;
    },
    [],
  );

  useEffect(() => {
    setLoading(true);
    reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, epoch, reload]);

  useEffect(() => {
    const ms = opts.refreshMs ?? (kind === "mock" ? 1000 : kind === "chain" ? 5000 : 10_000);
    const stopPoll = pollVisible(reload, ms);
    return () => stopPoll();
  }, [reload, opts.refreshMs, kind]);

  useEffect(() => {
    if (!opts.market) return;
    let pending: ReturnType<typeof setTimeout> | null = null;
    // A hidden tab doesn't reload on each update; it reloads once when shown again.
    let missed = false;
    const offShown = onShown(() => {
      if (missed) {
        missed = false;
        reload();
      }
    });
    const offStream = onStream((m) => {
      if (opts.market !== "*" && m.market !== opts.market) return;
      if (isHidden()) {
        missed = true;
        return;
      }
      if (pending) return;
      pending = setTimeout(() => {
        pending = null;
        reload();
      }, 250);
    });
    return () => {
      offShown();
      offStream();
      if (pending) clearTimeout(pending);
    };
  }, [onStream, opts.market, reload]);

  return { data, error, loading, reload };
}
