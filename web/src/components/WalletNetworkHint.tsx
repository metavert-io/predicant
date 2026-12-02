import { HAS_FAUCET } from "../lib/cash";
import { useActor } from "../lib/wallet";

/**
 * Wallets check every transaction against the network they're set to. Phantom
 * defaults to mainnet, where Predicant's devnet program doesn't exist, so it
 * warns about every order and can refuse to sign until Testnet Mode is on.
 */
export function WalletNetworkHint({ className = "" }: { className?: string }) {
  const actor = useActor();
  if (!HAS_FAUCET || actor.demo || !actor.address) return null;
  const phantom = /phantom/i.test(actor.walletName ?? "");
  return (
    <p className={`text-[13px] leading-relaxed text-muted ${className}`}>
      {phantom ? (
        <>
          Phantom warns about every order unless it's on devnet: <strong className="text-soft">Settings → Developer Settings → Testnet Mode</strong>, then
          choose Solana Devnet.
        </>
      ) : (
        <>Set your wallet to Solana devnet, or it will warn about every order and may refuse to sign.</>
      )}
    </p>
  );
}
