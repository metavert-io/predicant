import { HAS_FAUCET } from "../lib/cash";
import { GUIDES } from "../lib/walletnet";
import { useActor } from "../lib/wallet";
import { useNetworkGuide } from "./WalletNetworkGuide";

/**
 * Wallets check every transaction against the network they're set to. On
 * mainnet Phantom blocks Predicant's devnet transactions, Solflare refuses
 * them and Backpack warns; the full guide (WalletNetworkGuide) shows before
 * the first transaction, and this line opens it again.
 */
export function WalletNetworkHint({ className = "" }: { className?: string }) {
  const actor = useActor();
  const guide = useNetworkGuide();
  if (!HAS_FAUCET || actor.demo || !actor.address) return null;
  const g = guide?.wallet ? GUIDES[guide.wallet] : null;
  return (
    <p className={`text-[13px] leading-relaxed text-muted ${className}`}>
      {g ? (
        <>
          {g.name} needs <strong className="text-soft">{g.setting}</strong>, or it {g.wallet === "backpack" ? "warns about" : "blocks"} every order.{" "}
          <button type="button" className="link text-soft" onClick={() => guide?.show()} data-testid="network-guide-open">
            Show me how
          </button>
        </>
      ) : (
        <>Set your wallet to Solana devnet, or it will warn about every order and may refuse to sign.</>
      )}
    </p>
  );
}
