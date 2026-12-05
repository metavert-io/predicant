/**
 * Getting a visitor's wallet onto Solana devnet before their first
 * transaction. Measured with the real extensions (December 2026):
 *
 * - Phantom (26.44) simulates on mainnet unless Testnet Mode is on, and then
 *   blocks every devnet transaction ("Request blocked: This dApp could be
 *   malicious"), followed by "Failed to simulate" and "Are you sure?" screens.
 *   A page can't tell which mode it's in: its Wallet Standard chains, features
 *   and provider are the same in both, and switching fires no event.
 * - Solflare (2.44) refuses outright on mainnet ("Network mismatch", only a
 *   Close button). It doesn't tell the page its network either.
 * - Backpack (0.10) only warns ("Transaction failed simulation") but lets it
 *   through, and it does tell: its `connection` (Wallet Standard feature
 *   `backpack:`, or `window.backpack.solana`) answers getGenesisHash with the
 *   cluster it really uses. On a custom devnet RPC it still says "Simulation is
 *   not supported on custom RPCs", which is harmless.
 *
 * So the guide shows for Phantom and Solflare until the visitor says the
 * setting is on (remembered per browser), and for Backpack only while it
 * reports a cluster other than devnet.
 */

export const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";

export type GuideWallet = "phantom" | "solflare" | "backpack";

/** The wallet a guide exists for, from the wallet adapter's name. */
export function guideWallet(name: string | null | undefined): GuideWallet | null {
  if (!name) return null;
  if (/phantom/i.test(name)) return "phantom";
  if (/solflare/i.test(name)) return "solflare";
  if (/backpack/i.test(name)) return "backpack";
  return null;
}

export interface GuideStep {
  /** What to press, as the wallet labels it. */
  label: string;
  /** One line of help. */
  note?: string;
  /** In the illustration: a switch turned on, or the choice ticked (otherwise a row to open). */
  mark?: "switch" | "check";
}

export interface Guide {
  wallet: GuideWallet;
  name: string;
  /** The setting, in a few words. */
  setting: string;
  /** What happens without it. */
  why: string;
  steps: GuideStep[];
  /** What the wallet shows once it's right. */
  done: string;
}

export const GUIDES: Record<GuideWallet, Guide> = {
  phantom: {
    wallet: "phantom",
    name: "Phantom",
    setting: "Testnet Mode on, with Solana Devnet",
    why: "Phantom checks every transaction on mainnet unless Testnet Mode is on. Predicant runs on devnet, so Phantom blocks every order with a full-screen “Request blocked” warning.",
    steps: [
      { label: "Settings", note: "Open Phantom, tap your account icon at the top left, then Settings." },
      { label: "Developer Settings" },
      { label: "Testnet Mode", note: "Turn it on.", mark: "switch" },
      { label: "Solana Devnet", note: "Make sure it's the network ticked.", mark: "check" },
    ],
    done: "Phantom shows “You are currently in Testnet Mode”.",
  },
  solflare: {
    wallet: "solflare",
    name: "Solflare",
    setting: "Network set to Devnet",
    why: "Solflare refuses devnet transactions while it's on mainnet (“Network mismatch”), with no way to approve them.",
    steps: [
      { label: "Settings", note: "Open Solflare and go to Settings." },
      { label: "General" },
      { label: "Network" },
      { label: "Devnet", note: "Choose it, then Continue.", mark: "check" },
    ],
    done: "Solflare's network reads Devnet.",
  },
  backpack: {
    wallet: "backpack",
    name: "Backpack",
    setting: "RPC Connection set to the devnet address",
    why: "Backpack is on mainnet, so it can't check Predicant's devnet transactions and warns that each one failed simulation. Backpack has no devnet switch; a custom RPC does it.",
    steps: [
      { label: "Settings", note: "Open Backpack, tap your avatar, then Settings." },
      { label: "Solana" },
      { label: "RPC Connection" },
      { label: "Custom", note: "Enter https://api.devnet.solana.com", mark: "check" },
    ],
    done: "Backpack then says “Simulation is not supported on custom RPCs”. That's expected; approve as usual.",
  },
};

/** The devnet RPC address Backpack's custom connection takes. */
export const DEVNET_RPC = "https://api.devnet.solana.com";

export type Choice = { choice: "on" | "later"; at: number };

/** "Remind me later" quiets the guide for this long. */
export const LATER_MS = 24 * 3600 * 1000;

const KEY = "predicant.walletNetworkGuide";

type Store = Pick<Storage, "getItem" | "setItem">;

function all(store: Store | null): Partial<Record<GuideWallet, Choice>> {
  try {
    const v = JSON.parse(store?.getItem(KEY) ?? "{}");
    return v && typeof v === "object" ? v : {};
  } catch {
    return {};
  }
}

export function readChoice(wallet: GuideWallet, store: Store | null = safeStorage()): Choice | null {
  const c = all(store)[wallet];
  return c && (c.choice === "on" || c.choice === "later") && typeof c.at === "number" ? c : null;
}

export function saveChoice(wallet: GuideWallet, choice: Choice["choice"], now = Date.now(), store: Store | null = safeStorage()): void {
  try {
    store?.setItem(KEY, JSON.stringify({ ...all(store), [wallet]: { choice, at: now } }));
  } catch {
    /* storage blocked: the guide may show again next visit */
  }
}

function safeStorage(): Store | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/**
 * Whether to show the guide before a transaction. `detected` is the cluster
 * the wallet reports (Backpack only; null when it can't tell).
 */
export function shouldShowGuide(wallet: GuideWallet | null, choice: Choice | null, detected: "devnet" | "other" | null, now = Date.now()): boolean {
  if (!wallet) return false;
  const snoozed = choice?.choice === "later" && now - choice.at < LATER_MS;
  // A wallet that says where it is: only when it isn't on devnet.
  if (detected) return detected !== "devnet" && !snoozed;
  // Backpack lets devnet transactions through with a warning; without a reading, don't interrupt.
  if (wallet === "backpack") return false;
  return choice?.choice !== "on" && !snoozed;
}

interface GenesisSource {
  getGenesisHash(): Promise<string>;
}

/** The cluster a wallet says it's on, when it says (Backpack's connection); null otherwise. */
export async function detectCluster(wallet: GuideWallet | null, standardWallet: unknown, win: unknown = typeof window === "undefined" ? undefined : window): Promise<"devnet" | "other" | null> {
  if (wallet !== "backpack") return null;
  const fromFeature = (standardWallet as { features?: Record<string, { backpack?: { connection?: GenesisSource } }> } | null)?.features?.["backpack:"]?.backpack?.connection;
  const fromWindow = (win as { backpack?: { solana?: { connection?: GenesisSource } } } | undefined)?.backpack?.solana?.connection;
  const conn = fromFeature ?? fromWindow;
  if (!conn || typeof conn.getGenesisHash !== "function") return null;
  try {
    const hash = await Promise.race([conn.getGenesisHash(), new Promise<null>((r) => setTimeout(() => r(null), 3000))]);
    if (typeof hash !== "string" || !hash) return null;
    return hash === DEVNET_GENESIS ? "devnet" : "other";
  } catch {
    return null;
  }
}
