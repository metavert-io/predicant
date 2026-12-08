import "@solana/wallet-adapter-react-ui/styles.css";
import { ConnectionProvider, useConnection, useWallet, WalletProvider } from "@solana/wallet-adapter-react";
import { useWalletModal, WalletModalProvider } from "@solana/wallet-adapter-react-ui";
import { Transaction } from "@solana/web3.js";
import { ReactNode, useMemo } from "react";
import { NetworkGuideProvider, useNetworkGuide } from "../components/WalletNetworkGuide";
import { config } from "./config";
import { DEMO_WALLET } from "./mock";
import type { Signer } from "./send";
import { askWallet } from "./walletwait";
import { WalletWaitNotice } from "../components/WalletWait";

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
        <WalletModalProvider>
          <NetworkGuideProvider>
            {children}
            <WalletWaitNotice />
          </NetworkGuideProvider>
        </WalletModalProvider>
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
  const guide = useNetworkGuide();
  const { connection } = useConnection();
  return useMemo<Actor>(() => {
    if (config.mock) {
      const demo: Signer = {
        publicKey: { toBase58: () => DEMO_WALLET },
        signTransaction: async (tx: Transaction) => tx,
      };
      return { address: DEMO_WALLET, signer: demo, demo: true, walletName: "Demo wallet", connect: () => undefined, disconnect: () => undefined };
    }
    // Before the wallet is asked to sign, the devnet guide for wallets that block devnet
    // transactions on mainnet. The visitor may spend a while in their wallet's settings, so a
    // transaction only the wallet signs gets a fresh blockhash afterwards.
    const ready = async (txs: Transaction[]) => {
      if (!guide || !(await guide.ensure())) return;
      const unsigned = txs.filter((tx) => tx.signatures.every((s) => !s.signature));
      if (!unsigned.length) return;
      const { blockhash, lastValidBlockHeight } = await connection.getLatestBlockhash("confirmed");
      for (const tx of unsigned) {
        tx.recentBlockhash = blockhash;
        tx.lastValidBlockHeight = lastValidBlockHeight;
      }
    };
    // The wallet asks in its own window, which may open behind this one or be left
    // unanswered: the wait is tracked so the page can say so and let the visitor out.
    const name = wallet?.adapter.name ?? null;
    const signer: Signer | null =
      publicKey && signTransaction
        ? {
            publicKey,
            signTransaction: async (tx) => {
              await ready([tx]);
              return askWallet(name, () => signTransaction(tx));
            },
            signAllTransactions: signAllTransactions
              ? async (txs) => {
                  await ready(txs);
                  return askWallet(name, () => signAllTransactions(txs));
                }
              : undefined,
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
  }, [publicKey, signTransaction, signAllTransactions, wallet, setVisible, disconnect, guide, connection]);
}
