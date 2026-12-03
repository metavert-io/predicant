// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot, Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const OWNER = "Vote111111111111111111111111111111111111111";
const calls = { gateway: 0, rpc: 0 };
const data: { kind: string; balances: ((owner: string) => Promise<{ owner: string; sol: number; usdc: number }>) | null } = { kind: "gateway", balances: null };

vi.mock("./wallet", () => ({ useActor: () => ({ address: OWNER }) }));
const chain = {
  connection: {
    getMultipleAccountsInfo: async () => {
      calls.rpc++;
      const token = new Uint8Array(165);
      new DataView(token.buffer).setBigUint64(64, 7_000_000n, true);
      return [{ lamports: 3_000_000 }, { data: token }];
    },
  },
};
const read = async () => ({ usdc: 0 });
vi.mock("./data", () => ({ useData: () => ({ chain, read, kind: data.kind, pnl: null, balances: data.balances }) }));

const { BalancesProvider, useBalances } = await import("./balances");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let seen: { sol: number | null; cash: number | null } = { sol: null, cash: null };
function Probe() {
  const b = useBalances();
  seen = { sol: b.sol, cash: b.cash };
  return null;
}

let host: HTMLDivElement;
let root: Root;
const render = async () => {
  await act(async () => root.render(createElement(BalancesProvider, null, createElement(Probe))));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
};

beforeEach(() => {
  calls.gateway = calls.rpc = 0;
  seen = { sol: null, cash: null };
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("wallet balances", () => {
  it("come from the gateway when it's the source, without touching Solana RPC", async () => {
    data.kind = "gateway";
    data.balances = async (owner) => (calls.gateway++, { owner, sol: 47_000_000, usdc: 96_500_000 });
    await render();
    expect(seen).toEqual({ sol: 47_000_000, cash: 96_500_000 });
    expect(calls).toEqual({ gateway: 1, rpc: 0 });
  });

  it("fall back to Solana RPC when the gateway can't answer", async () => {
    data.kind = "gateway";
    data.balances = async () => {
      calls.gateway++;
      throw new Error("429");
    };
    await render();
    expect(seen).toEqual({ sol: 3_000_000, cash: 7_000_000 });
    expect(calls).toEqual({ gateway: 1, rpc: 1 });
  });

  it("are read from Solana RPC when reading the chain directly", async () => {
    data.kind = "chain";
    data.balances = null;
    await render();
    expect(seen).toEqual({ sol: 3_000_000, cash: 7_000_000 });
    expect(calls.rpc).toBe(1);
  });
});
