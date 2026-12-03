import { ArrowSquareOut, CheckCircle, Fire, Gift, LockSimple, SealCheck } from "@phosphor-icons/react";
import { useState } from "react";
import { ErrorNote, Skeleton } from "../components/bits";
import { useDialog } from "../components/Dialog";
import { FinalityTimer } from "../components/tx";
import { allSlots, askText, BadgeItem, displayName, stem } from "../lib/badges";
import { config, explorerUrl } from "../lib/config";
import type { SendProgress } from "../lib/send";
import { useBadges } from "../lib/useBadges";
import { useActor } from "../lib/wallet";

const ORDER = { claimable: 0, owned: 1, locked: 2, burned: 3 } as const;

/** Public files are served next to the app (relative paths, so any host or IPFS path works). */
const asset = (p: string) => p.replace(/^\//, "");

function Art({ b }: { b: Pick<BadgeItem, "slug" | "tier" | "name"> }) {
  const [broken, setBroken] = useState(false);
  if (broken) {
    return (
      <div className="badge-art badge-art--blank" aria-hidden>
        {b.name[0]}
      </div>
    );
  }
  return <img className="badge-art" src={asset(`/badges/${stem(b.slug, b.tier)}.png`)} alt="" loading="lazy" decoding="async" onError={() => setBroken(true)} />;
}

function TierChip({ tier }: { tier: BadgeItem["tier"] }) {
  if (!tier) return null;
  const color = tier === "gold" ? "#e3c071" : tier === "silver" ? "#c9cdd2" : "#c08a5a";
  return (
    <span className="inline-flex h-6 items-center rounded-sm px-2 text-[12px] font-medium" style={{ color, background: `color-mix(in oklab, ${color} 14%, transparent)` }}>
      {tier[0].toUpperCase() + tier.slice(1)}
    </span>
  );
}

function Progress({ b }: { b: BadgeItem }) {
  const { current, target, text } = b.progress;
  const pct = target > 0 ? Math.min(100, (current / target) * 100) : 0;
  return (
    <div className="mt-4">
      <div className="meter" role="progressbar" aria-valuemin={0} aria-valuemax={target} aria-valuenow={Math.min(current, target)} aria-label={`${b.name} progress`}>
        <span style={{ width: `${pct}%` }} />
      </div>
      {text && <p className="num mt-2 text-[13px] text-muted">{text}</p>}
    </div>
  );
}

function BadgeCard({ b, busy, onMint, onBurn, chainOnly }: { b: BadgeItem; busy: boolean; onMint(): void; onBurn(): void; chainOnly: boolean }) {
  return (
    <li className="card badge-card p-5" data-state={b.state}>
      <div className="mx-auto w-[60%] max-w-[180px]">
        <Art b={b} />
      </div>
      <div className="mt-5 flex items-center gap-2">
        <h3 className="text-[20px] leading-tight">{b.name}</h3>
        <TierChip tier={b.tier} />
      </div>
      <p className="mt-2 flex-1 text-[15px] leading-snug text-soft">{askText(b)}</p>

      {b.state === "locked" && !chainOnly && b.progress.target > 1 && <Progress b={b} />}

      <div className="mt-5 flex min-h-[36px] flex-wrap items-center gap-3">
        {b.state === "claimable" && (
          <button type="button" className="btn btn--primary btn--sm" disabled={busy} onClick={onMint}>
            <Gift size={16} aria-hidden /> Mint
          </button>
        )}
        {b.state === "owned" && (
          <>
            <span className="inline-flex items-center gap-1.5 text-[14px]" style={{ color: "var(--yes)" }}>
              <CheckCircle size={16} weight="fill" aria-hidden /> In your wallet
            </span>
            <a className="link inline-flex items-center gap-1 text-[14px]" href={explorerUrl("address", b.mint)} target="_blank" rel="noreferrer">
              Explorer <ArrowSquareOut size={13} aria-hidden />
            </a>
            <button type="button" className="btn btn--secondary btn--sm ml-auto" disabled={busy} onClick={onBurn}>
              <Fire size={16} aria-hidden /> Burn
            </button>
          </>
        )}
        {b.state === "locked" && (
          <span className="inline-flex items-center gap-1.5 text-[14px] text-muted">
            <LockSimple size={15} aria-hidden /> {chainOnly ? "Not held" : "Not earned yet"}
          </span>
        )}
        {b.state === "burned" && <span className="text-[14px] text-muted">Burned. It can't be minted again.</span>}
      </div>
    </li>
  );
}

export function RewardsPage() {
  const actor = useActor();
  const { view, loading, error, reload, mint, burn } = useBadges();
  const { confirm, toast } = useDialog();
  const [busy, setBusy] = useState<string | null>(null);
  const [progress, setProgress] = useState<SendProgress | null>(null);

  const run = async (b: BadgeItem, what: "mint" | "burn") => {
    const name = displayName(b);
    if (what === "burn") {
      const ok = await confirm({
        title: `Burn your ${name} badge?`,
        body: "It leaves your wallet for good and can't be minted again. The rent for its token account comes back to you.",
        confirmLabel: "Burn it",
        danger: true,
      });
      if (!ok) return;
    }
    setBusy(stem(b.slug, b.tier));
    setProgress(null);
    try {
      await (what === "mint" ? mint(b, setProgress) : burn(b, setProgress));
      toast({ title: what === "mint" ? `${name} is in your wallet` : `${name} burned`, tone: "ok" });
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      toast({ title: what === "mint" ? "The badge wasn't minted" : "The badge wasn't burned", body: msg, tone: "error" });
      setProgress((p) => (p ? { ...p, phase: "error", error: msg } : null));
    } finally {
      setBusy(null);
    }
  };

  const items = view ? [...view.badges].sort((a, b) => ORDER[a.state] - ORDER[b.state]) : [];
  const chainOnly = !!view?.chainOnly;

  return (
    <div className="wrap pb-8 pt-10">
      <div className="flex flex-wrap items-end justify-between gap-6">
        <div>
          <h1 className="text-[40px] sm:text-[56px]">Rewards</h1>
          <p className="mt-3 max-w-[62ch] text-soft">
            Badges for what you've done on Predicant. Each one is a token in your wallet that can't be sold or sent to anyone else. Minting costs the network fee plus about 0.008 SOL kept
            as rent.
          </p>
        </div>
        {view && (
          <dl className="flex gap-8">
            <div>
              <dt className="label">Ready to mint</dt>
              <dd className="num mt-1 text-[28px]" style={{ color: view.claimable ? "var(--p-accent)" : undefined }}>
                {view.claimable}
              </dd>
            </div>
            <div>
              <dt className="label">In your wallet</dt>
              <dd className="num mt-1 text-[28px]">{view.owned}</dd>
            </div>
          </dl>
        )}
      </div>

      {!actor.address && (
        <div className="card mt-8 flex flex-wrap items-center justify-between gap-4 p-6">
          <p className="text-soft">Connect a wallet to see how close you are to each badge.</p>
          <button type="button" className="btn btn--primary" onClick={actor.connect}>
            Connect wallet
          </button>
        </div>
      )}

      {chainOnly && (
        <p className="card mt-8 p-5 text-[15px] text-soft" role="status">
          {config.gatewayUrl ? "The gateway isn't answering, so" : "This build reads Solana directly, so"} progress and minting aren't available here. Badges you hold still show, and you can burn them.
        </p>
      )}
      {view && !chainOnly && !view.attested_available && (
        <p className="card mt-8 p-5 text-[15px] text-soft" role="status">
          This gateway can't vouch for badges right now, so only Called It, Market Maker and Witness can be minted.
        </p>
      )}

      {progress && (
        <div className="mt-8 max-w-[520px]">
          <FinalityTimer progress={progress} />
        </div>
      )}

      {error && !view && (
        <div className="mt-8">
          <ErrorNote error={error} onRetry={reload} />
        </div>
      )}

      {actor.address && loading && !view && (
        <ul className="mt-10 grid gap-5 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {Array.from({ length: 8 }, (_, i) => (
            <li key={i} className="card p-5">
              <Skeleton className="mx-auto aspect-square w-[60%] rounded-full" />
              <Skeleton className="mt-5 h-6 w-1/2" />
              <Skeleton className="mt-3 h-4 w-full" />
            </li>
          ))}
        </ul>
      )}

      {view && (
        <ul className="mt-10 grid gap-5 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {items.map((b) => (
            <BadgeCard key={stem(b.slug, b.tier)} b={b} chainOnly={chainOnly} busy={busy !== null} onMint={() => void run(b, "mint")} onBurn={() => void run(b, "burn")} />
          ))}
        </ul>
      )}

      {!actor.address && (
        <ul className="mt-10 grid gap-5 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {allSlots().map(({ entry, tier }) => (
            <li key={stem(entry.slug, tier)} className="card badge-card p-5" data-state="locked">
              <div className="mx-auto w-[60%] max-w-[180px]">
                <Art b={{ slug: entry.slug, tier, name: entry.name }} />
              </div>
              <div className="mt-5 flex items-center gap-2">
                <h3 className="text-[20px] leading-tight">{entry.name}</h3>
                <TierChip tier={tier} />
              </div>
              <p className="mt-2 text-[15px] leading-snug text-soft">{askText({ slug: entry.slug, tier, description: entry.description })}</p>
            </li>
          ))}
        </ul>
      )}

      <section className="mt-16 max-w-[70ch] text-[15px] leading-relaxed text-soft">
        <h2 className="flex items-center gap-2 text-[24px] text-ink">
          <SealCheck size={22} aria-hidden style={{ color: "var(--p-accent)" }} /> How badges are checked
        </h2>
        <p className="mt-3">
          Called It, Market Maker and Witness are checked by the badge program itself, straight from your Predicant accounts. Called It has to be minted while you still hold the winning
          shares, so mint it before you cash them in.
        </p>
        <p className="mt-3">
          The rest are counted by the gateway from your past trades. When you mint one, the gateway signs a short-lived note saying you earned it and which transactions show it, and the
          badge program checks that note. Before your wallet opens, this page checks that the transaction only mints the badge you clicked, to your wallet, paid by you.
        </p>
        <p className="mt-3">Burning is final: the badge can't be minted again.</p>
      </section>
    </div>
  );
}
