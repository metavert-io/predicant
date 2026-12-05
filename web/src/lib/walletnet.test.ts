import { describe, expect, it } from "vitest";
import { detectCluster, DEVNET_GENESIS, GUIDES, guideWallet, LATER_MS, readChoice, saveChoice, shouldShowGuide } from "./walletnet";

function memory(): Storage {
  const m = new Map<string, string>();
  return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => void m.set(k, v) } as Storage;
}

const MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";

describe("which wallets get the devnet guide", () => {
  it("goes by the wallet adapter's name", () => {
    expect(guideWallet("Phantom")).toBe("phantom");
    expect(guideWallet("Solflare")).toBe("solflare");
    expect(guideWallet("Backpack")).toBe("backpack");
    expect(guideWallet("Glow")).toBeNull();
    expect(guideWallet(null)).toBeNull();
  });

  it("names the real settings path for each", () => {
    expect(GUIDES.phantom.steps.map((s) => s.label)).toEqual(["Settings", "Developer Settings", "Testnet Mode", "Solana Devnet"]);
    expect(GUIDES.solflare.steps.map((s) => s.label)).toEqual(["Settings", "General", "Network", "Devnet"]);
    expect(GUIDES.backpack.steps.map((s) => s.label)).toEqual(["Settings", "Solana", "RPC Connection", "Custom"]);
  });
});

describe("when the guide shows", () => {
  const now = 1_800_000_000_000;
  it("Phantom and Solflare: until the visitor says it's on, quiet for a day after 'later'", () => {
    for (const w of ["phantom", "solflare"] as const) {
      expect(shouldShowGuide(w, null, null, now)).toBe(true);
      expect(shouldShowGuide(w, { choice: "on", at: now - 1 }, null, now)).toBe(false);
      expect(shouldShowGuide(w, { choice: "later", at: now - 60_000 }, null, now)).toBe(false);
      expect(shouldShowGuide(w, { choice: "later", at: now - LATER_MS - 1 }, null, now)).toBe(true);
    }
  });

  it("Backpack: only when it reports a cluster other than devnet, even after 'on'", () => {
    expect(shouldShowGuide("backpack", null, null, now)).toBe(false);
    expect(shouldShowGuide("backpack", null, "devnet", now)).toBe(false);
    expect(shouldShowGuide("backpack", null, "other", now)).toBe(true);
    expect(shouldShowGuide("backpack", { choice: "on", at: now - 1 }, "other", now)).toBe(true);
    expect(shouldShowGuide("backpack", { choice: "later", at: now - 1 }, "other", now)).toBe(false);
  });

  it("never for other wallets", () => {
    expect(shouldShowGuide(null, null, null, now)).toBe(false);
  });
});

describe("the remembered answer", () => {
  it("is kept per wallet in this browser", () => {
    const s = memory();
    expect(readChoice("phantom", s)).toBeNull();
    saveChoice("phantom", "on", 5, s);
    saveChoice("solflare", "later", 7, s);
    expect(readChoice("phantom", s)).toEqual({ choice: "on", at: 5 });
    expect(readChoice("solflare", s)).toEqual({ choice: "later", at: 7 });
    expect(readChoice("backpack", s)).toBeNull();
  });

  it("survives junk and blocked storage", () => {
    const s = memory();
    s.setItem("predicant.walletNetworkGuide", "{not json");
    expect(readChoice("phantom", s)).toBeNull();
    s.setItem("predicant.walletNetworkGuide", JSON.stringify({ phantom: { choice: "maybe", at: 1 } }));
    expect(readChoice("phantom", s)).toBeNull();
    const blocked = { getItem: () => null, setItem: () => { throw new Error("blocked"); } } as unknown as Storage;
    expect(() => saveChoice("phantom", "on", 1, blocked)).not.toThrow();
  });
});

describe("reading the wallet's cluster", () => {
  const backpack = (hash: string | Error) => ({
    features: { "backpack:": { backpack: { connection: { getGenesisHash: async () => { if (hash instanceof Error) throw hash; return hash; } } } } },
  });
  it("Backpack tells through its connection", async () => {
    expect(await detectCluster("backpack", backpack(DEVNET_GENESIS), {})).toBe("devnet");
    expect(await detectCluster("backpack", backpack(MAINNET_GENESIS), {})).toBe("other");
    expect(await detectCluster("backpack", backpack(new Error("offline")), {})).toBeNull();
    expect(await detectCluster("backpack", null, {})).toBeNull();
    const win = { backpack: { solana: { connection: { getGenesisHash: async () => MAINNET_GENESIS } } } };
    expect(await detectCluster("backpack", null, win)).toBe("other");
  });

  it("Phantom and Solflare don't say", async () => {
    expect(await detectCluster("phantom", backpack(DEVNET_GENESIS), {})).toBeNull();
    expect(await detectCluster("solflare", null, {})).toBeNull();
  });
});
