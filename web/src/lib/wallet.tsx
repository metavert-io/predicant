import "@solana/wallet-adapter-react-ui/styles.css";
import { ConnectionProvider, useWallet, WalletProvider } from "@solana/wallet-adapter-react";
import { useWalletModal, WalletModalProvider } from "@solana/wallet-adapter-react-ui";
import { Transaction } from "@solana/web3.js";
import { ReactNode, useMemo } from "react";
import { config } from "./config";
import { DEMO_WALLET } from "./mock";
import type { Signer } from "./send";

/**
 * Wallets are found through the Wallet Standard (Phantom, Solflare, Backpack
 * and any other standard wallet), so no adapter list is needed. Nothing
 * connects until the visitor asks; browsing works with no wallet at all.
 */
export function WalletProviders({ children }: { children: ReactNode }) {
  const wallets = useMemo(() => [], []);
  return (
    <ConnectionProvider endpoint={config.rpcUrl} config={{ commitment: "confirmed", wsEndpoint: config.rpcWsUrl }}>
      <WalletProvider wallets={wallets} autoConnect>
        <WalletModalProvider>{children}</WalletModalProvider>
      </WalletProvider>
    </ConnectionProvider>
  );
}

export interface Actor {
  /** The connected wallet (or the demo wallet in demo mode). */
  address: string | null;
  signer: Signer | null;
  demo: boolean;
  walletName: string | null;
  connect(): void;
  disconnect(): void;
}

export function useActor(): Actor {
  const { publicKey, signTransaction, signAllTransactions, wallet, disconnect } = useWallet();
  const { setVisible } = useWalletModal();
  return useMemo<Actor>(() => {
    if (config.mock) {
      const demo: Signer = {
        publicKey: { toBase58: () => DEMO_WALLET },
        signTransaction: async (tx: Transaction) => tx,
      };
      return { address: DEMO_WALLET, signer: demo, demo: true, walletName: "Demo wallet", connect: () => undefined, disconnect: () => undefined };
    }
    const signer: Signer | null =
      publicKey && signTransaction
        ? {
            publicKey,
            signTransaction: (tx) => signTransaction(tx),
            signAllTransactions: signAllTransactions ? (txs) => signAllTransactions(txs) : undefined,
          }
        : null;
    return {
      address: publicKey?.toBase58() ?? null,
      signer,
      demo: false,
      walletName: wallet?.adapter.name ?? null,
      connect: () => setVisible(true),
      disconnect: () => void disconnect(),
    };
  }, [publicKey, signTransaction, signAllTransactions, wallet, setVisible, disconnect]);
}
