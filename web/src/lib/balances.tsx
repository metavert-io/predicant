/**
 * The connected wallet's devnet SOL and pUSDC, shared by the header, the
 * empty-wallet banner and the faucet page. One call per refresh: to the gateway
 * when it's the source (it reads with its own RPC), else to Solana RPC directly.
 */
import { PublicKey } from "@solana/web3.js";
import { createContext, ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { CASH_MINT } from "./cash";
import { config } from "./config";
import { TOKEN_PROGRAM } from "./constants";
import { useData } from "./data";
import * as pda from "./pda";
import type { PnlView } from "./types";
import { useActor } from "./wallet";
import { pollVisible } from "./visible";

export interface Balances {
  /** Lamports; null until the first read (or with no wallet). */
  sol: number | null;
  /** pUSDC base units (6 decimals); null until the first read. */
  cash: number | null;
  /** Gain or loss across the wallet's markets (null without the gateway). */
  pnl: PnlView | null;
  /** Read again now (after a faucet claim or a trade). */
  reload(): void;
  /** A trade is on its way: the numbers above are about to change. */
  updating: boolean;
  /** Mark a trade (by id) as on its way or arrived; balances are read again when the last one arrives. */
  hold(id: string, active: boolean): void;
}

const Ctx = createContext<Balances>({ sol: null, cash: null, pnl: null, reload: () => undefined, updating: false, hold: () => undefined });

const EVERY_MS = 15_000;

/** The token amount in an SPL token account's data (offset 64, u64 little-endian). */
function tokenAmount(data: Uint8Array): number {
  const v = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return Number(v.getBigUint64(64, true));
}

export function BalancesProvider({ children }: { children: ReactNode }) {
  const { chain, read, kind, pnl: pnlOf, balances: fromGateway } = useData();
  const actor = useActor();
  const owner = actor.address;
  const [state, setState] = useState<{ owner: string | null; sol: number | null; cash: number | null; pnl: PnlView | null }>({ owner: null, sol: null, cash: null, pnl: null });
  const seq = useRef(0);

  const load = useCallback(async () => {
    if (!owner) return;
    const mine = ++seq.current;
    try {
      let sol: number;
      let cash: number;
      if (config.mock || kind === "mock") {
        const p = await read((s) => s.portfolio(owner));
        sol = 2_000_000_000;
        cash = p.usdc;
      } else {
        const viaGateway = fromGateway ? await fromGateway(owner).catch(() => null) : null;
        if (viaGateway) {
          sol = viaGateway.sol;
          cash = viaGateway.usdc;
        } else {
          const me = new PublicKey(owner);
          const [acct, ata] = await chain.connection.getMultipleAccountsInfo([me, pda.ata(me, new PublicKey(CASH_MINT), TOKEN_PROGRAM)]);
          sol = acct?.lamports ?? 0;
          cash = ata ? tokenAmount(ata.data) : 0;
        }
      }
      const pnl = pnlOf ? await pnlOf(owner).catch(() => null) : null;
      if (mine === seq.current) setState({ owner, sol, cash, pnl });
    } catch {
      /* keep the last reading; the next poll tries again */
    }
  }, [owner, chain, read, kind, pnlOf, fromGateway]);

  useEffect(() => {
    if (!owner) return;
    void load();
    const stopPoll = pollVisible(() => void load(), EVERY_MS);
    return () => stopPoll();
  }, [owner, load]);

  const reload = useCallback(() => {
    void load();
    // A just-sent transaction can take a couple of seconds to show at "confirmed".
    setTimeout(() => void load(), 2_500);
    setTimeout(() => void load(), 6_000);
  }, [load]);

  // Trades on their way. When the last one arrives the balances are read once
  // more, and "updating" stays on until that read lands: no extra polling.
  const [holds, setHolds] = useState<ReadonlySet<string>>(() => new Set());
  const [rereading, setRereading] = useState(false);
  const hold = useCallback((id: string, active: boolean) => {
    setHolds((h) => {
      if (h.has(id) === active) return h;
      const n = new Set(h);
      if (active) n.add(id);
      else n.delete(id);
      return n;
    });
  }, []);
  const hadHolds = useRef(false);
  useEffect(() => {
    if (holds.size > 0) {
      hadHolds.current = true;
      return;
    }
    if (!hadHolds.current) return;
    hadHolds.current = false;
    let live = true;
    setRereading(true);
    void load().finally(() => {
      if (live) setRereading(false);
    });
    return () => {
      live = false;
      setRereading(false);
    };
  }, [holds, load]);
  const updating = holds.size > 0 || rereading;

  const value = useMemo<Balances>(
    () =>
      state.owner === owner && owner
        ? { sol: state.sol, cash: state.cash, pnl: state.pnl, reload, updating, hold }
        : { sol: null, cash: null, pnl: null, reload, updating: false, hold },
    [state, owner, reload, updating, hold],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useBalances(): Balances {
  return useContext(Ctx);
}
