/** Build-time settings (Vite env). Every value has a working default for devnet. */
// Outside Vite (the agent tool under tsx) there is no import.meta.env; every value then takes its default.
const env: Partial<ImportMetaEnv> = import.meta.env ?? {};

function clean(v: string | undefined): string | undefined {
  const s = v?.trim();
  return s ? s : undefined;
}

/** The project's devnet wallet: it funds new users' first SOL and the demo's bots. The default Donate address off mainnet. */
export const DEVNET_DONATE_ADDRESS = "2itiytomjHAhN3y6Ld7Ebu1duhb7zqHH883sr8PNX7Mb";

export const config = {
  /** Optional gateway, e.g. http://127.0.0.1:4881. Without it the app reads Solana directly. */
  gatewayUrl: clean(env.VITE_GATEWAY_URL)?.replace(/\/+$/, ""),
  rpcUrl: clean(env.VITE_RPC_URL) ?? "https://api.devnet.solana.com",
  /** Optional separate websocket endpoint for the RPC (defaults to the RPC URL's ws:// form). */
  rpcWsUrl: clean(env.VITE_RPC_WS_URL),
  cluster: (clean(env.VITE_CLUSTER) ?? "devnet") as "devnet" | "mainnet-beta" | "localnet",
  /** Devnet test USDC (6 decimals). */
  collateralMint: clean(env.VITE_COLLATERAL_MINT),
  /** Fixture data, no network at all. */
  mock: env.VITE_MOCK === "1" || env.VITE_MOCK === "true",
  /**
   * Where the footer's Donate button sends SOL. Off mainnet it defaults to the
   * project's devnet wallet (it funds new users' first SOL and the demo's bots); on mainnet
   * there's no default, so the button only shows when this is set.
   */
  donateAddress: clean(env.VITE_DONATE_ADDRESS) ?? ((clean(env.VITE_CLUSTER) ?? "devnet") === "mainnet-beta" ? undefined : DEVNET_DONATE_ADDRESS),
};

export function explorerUrl(kind: "address" | "tx", id: string): string {
  const cluster = config.cluster === "mainnet-beta" ? "" : `?cluster=${config.cluster === "localnet" ? "custom" : config.cluster}`;
  return `https://explorer.solana.com/${kind}/${id}${cluster}`;
}
