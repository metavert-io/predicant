/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly VITE_GATEWAY_URL?: string;
  readonly VITE_RPC_URL?: string;
  readonly VITE_RPC_WS_URL?: string;
  readonly VITE_CLUSTER?: string;
  readonly VITE_COLLATERAL_MINT?: string;
  readonly VITE_MOCK?: string;
  /** Where the footer's Donate button sends SOL (defaults to the project's devnet wallet off mainnet). */
  readonly VITE_DONATE_ADDRESS?: string;
  /** The commit the build came from (browser error reports carry it). */
  readonly VITE_COMMIT?: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}
