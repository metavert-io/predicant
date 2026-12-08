import { CircleNotch, Drop, Gift, List, SignOut, TrendDown, TrendUp, Wallet, X } from "@phosphor-icons/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link, NavLink, Outlet, useLocation } from "react-router";
import { config, explorerUrl } from "../lib/config";
import { PROGRAM_ID } from "../lib/constants";
import { shortAddr, signedPct, signedUsd, solAmount as solText, usd } from "../lib/format";
import { useBalances } from "../lib/balances";
import { CASH, HAS_FAUCET } from "../lib/cash";
import { useActor } from "../lib/wallet";
import { closestBadge, displayName } from "../lib/badges";
import { useBadges } from "../lib/useBadges";
import { useDialog } from "./Dialog";
import { DonateButton } from "./Donate";
import { PROTOCOL, ProtocolMenu } from "./ProtocolMenu";
import { usePortfolioUpdates } from "./MyPosition";
import type { PortfolioUpdates } from "../lib/mypositions";
import { SourceSwitch } from "./SourceSwitch";
import { TimeZoneSwitch } from "./TimeZoneSwitch";
import { WelcomeModal } from "./Welcome";
import { ChecklistButton } from "./Onboarding";
import { openChecklist } from "../lib/onboarding";
import { scrollToSection } from "../lib/scroll";

/** The header's own links, in order. */
const NAV = [
  ["/", "Markets"],
  ["/live", "Live"],
  ["/create", "Create"],
  ["/portfolio", "Portfolio"],
  ...(HAS_FAUCET ? ([["/faucet", "Faucet"]] as const) : []),
] as const;

/** The footer's "Use it" list (the white paper sits under "Check it"). */
const FOOTER_USE = [
  ["/", "Markets"],
  ["/live", "Live"],
  ["/create", "Create"],
  ["/witnesses", "Witnesses"],
  ["/sources", "Sources"],
  ["/portfolio", "Portfolio"],
  ["/agents", "Agents and API"],
  ...(HAS_FAUCET ? ([["/faucet", "Faucet"]] as const) : []),
] as const;

/** A header item with no room in the row: out of the flow and unseen, but still measurable. */
const offRow = "invisible pointer-events-none absolute left-0 top-0";

/** Links that leave the app open in a new tab. */
const EXT = { target: "_blank", rel: "noopener noreferrer" } as const;

/** A nav label; Live carries a small pulsing dot. */
function NavLabel({ to, label }: { to: string; label: string }) {
  if (to === "/portfolio")
    return (
      <>
        {label}
        <PortfolioBadge />
      </>
    );
  if (to !== "/live") return <>{label}</>;
  return (
    <>
      <span className="live-dot live-dot--sm mr-1.5 inline-block align-middle" aria-hidden />
      {label}
    </>
  );
}

/** "2 to redeem (170.00 pUSDC) · 1 new result", or null when there's nothing. */
function updatesWords(u: PortfolioUpdates | null): string | null {
  if (!u || u.count === 0) return null;
  const parts = [];
  if (u.redeem.length) parts.push(`${u.redeem.length} to redeem (${usd(u.redeemTotal)} ${CASH})`);
  if (u.results.length) parts.push(`${u.results.length} new result${u.results.length === 1 ? "" : "s"}`);
  return parts.join(" · ");
}

/**
 * The Portfolio link's count: settled markets with something to redeem (gold,
 * until redeemed) plus new results that pay nothing (grey, until the Portfolio
 * page is opened).
 */
function PortfolioBadge() {
  const { updates } = usePortfolioUpdates();
  const words = updatesWords(updates);
  if (!updates || !words) return null;
  return (
    <>
      <span className="sr-only">, {words}</span>
      <span className={`nav-badge num ${updates.redeem.length ? "nav-badge--money" : ""}`} title={words} aria-hidden data-testid="portfolio-badge">
        {updates.count > 9 ? "9+" : updates.count}
      </span>
    </>
  );
}

/**
 * How many of the header's items fit in `nav`, in order. Items that don't fit
 * are taken out of the row (they stay measurable off to the side) and live in
 * the menu, which opens from the menu button.
 */
function useFit(nav: React.RefObject<HTMLElement | null>, count: number, gapPx: number): number {
  const [fit, setFit] = useState(count);
  useLayoutEffect(() => {
    const el = nav.current;
    if (!el) return;
    const measure = () => {
      const room = el.clientWidth;
      const items = Array.from(el.children) as HTMLElement[];
      let used = 0;
      let n = 0;
      for (const item of items) {
        const w = item.getBoundingClientRect().width;
        const next = used + (n > 0 ? gapPx : 0) + w;
        if (next > room) break;
        used = next;
        n += 1;
      }
      setFit(n);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    // An item that changes width (a count appearing on a link) measures again too.
    for (const item of Array.from(el.children)) ro.observe(item);
    void document.fonts?.ready.then(measure);
    return () => ro.disconnect();
  }, [nav, count, gapPx]);
  return fit;
}

function Logo() {
  return (
    <Link to="/" className="flex min-w-0 items-center gap-2.5 text-[20px] text-ink no-underline" aria-label="Predicant home">
      <span className="mark shrink-0" aria-hidden />
      <span className="truncate" style={{ fontFamily: "var(--font-display)", letterSpacing: "-0.02em" }}>
        Predicant
      </span>
    </Link>
  );
}

function ClusterPill({ className = "" }: { className?: string }) {
  return (
    <span className={`inline-flex h-7 shrink-0 items-center rounded-sm px-2 text-[13px] font-medium ${className}`} style={{ background: "color-mix(in oklab, var(--p-accent) 16%, transparent)", color: "var(--p-accent)" }}>
      {config.mock ? "Demo" : config.cluster === "mainnet-beta" ? "Mainnet" : config.cluster === "localnet" ? "Localnet" : "Devnet"}
    </span>
  );
}

/** The connected wallet's SOL and pUSDC, each a link to the faucet page. */
function BalancesLine({ className = "" }: { className?: string }) {
  const actor = useActor();
  const { sol: lamports, cash, updating } = useBalances();
  if (!actor.address) return null;
  const item = (value: string, unit: string, empty: boolean) => {
    const body = (
      <>
        <span className="num" style={empty ? { color: "var(--p-accent)" } : undefined}>
          {value}
        </span>{" "}
        {unit}
      </>
    );
    return HAS_FAUCET ? (
      <Link to="/faucet" className="text-soft no-underline hover:text-ink" title={`${unit}: get more on the Faucet page`}>
        {body}
      </Link>
    ) : (
      <span className="text-soft">{body}</span>
    );
  };
  return (
    <div className={`flex items-center gap-2 text-[12px] leading-none ${className}`} aria-label="Wallet balances">
      {item(lamports === null ? "…" : solText(lamports), "SOL", lamports === 0)}
      <span className="text-muted" aria-hidden>
        ·
      </span>
      {item(cash === null ? "…" : usd(cash), CASH, cash === 0)}
      {updating && (
        <span className="inline-flex items-center gap-1 text-muted" role="status" title="A trade is on its way; these numbers update when it lands.">
          <CircleNotch size={11} className="animate-spin" aria-hidden />
          <span className="sr-only">Updating after your trade</span>
        </span>
      )}
    </div>
  );
}

/** Header: what the wallet's positions are worth and how it has done overall, linking to Portfolio. */
function PortfolioStat() {
  const actor = useActor();
  const { pnl } = useBalances();
  if (!actor.address || !pnl || (pnl.cost === 0 && pnl.value === 0 && pnl.received === 0)) return null;
  const up = pnl.pnl > 0;
  const down = pnl.pnl < 0;
  const color = up ? "var(--yes)" : down ? "var(--no)" : "var(--soft)";
  return (
    <Link
      to="/portfolio"
      className="hidden flex-col items-end gap-1.5 text-right no-underline lg:flex xl:hidden min-[1440px]:flex"
      title="Positions at today's prices. The change is everything you got back plus what you hold now, minus everything you spent, fees included."
    >
      <span className="text-[12px] leading-none text-muted">
        Positions <span className="num text-ink">{usd(pnl.value)}</span> {CASH}
      </span>
      <span className="num flex items-center gap-1 text-[13px] leading-none" style={{ color }}>
        {up ? <TrendUp size={14} aria-hidden /> : down ? <TrendDown size={14} aria-hidden /> : null}
        {signedUsd(pnl.pnl)}
        {pnl.pnl_pct !== null && <span>({signedPct(pnl.pnl_pct)})</span>}
      </span>
    </Link>
  );
}

/**
 * Header: a gift box linking to Rewards, with a count when a badge is ready to
 * mint, and a ring and percentage for the badge closest to unlocking.
 */
function RewardsButton() {
  const actor = useActor();
  const { view, refresh } = useBadges();
  if (!actor.address) return null;
  const n = view?.claimable ?? 0;
  const next = closestBadge(view);
  const pct = next ? Math.floor(next.share * 100) : null;
  const nextWords = next ? `${pct}% of the way to ${displayName(next.badge)}${next.badge.progress.text ? ` (${next.badge.progress.text})` : ""}` : null;
  const ready = n > 0 ? `${n} badge${n === 1 ? "" : "s"} ready to mint` : null;
  const words = [ready, nextWords].filter(Boolean).join(". ");
  // The ring: a rounded square path around the button, drawn as far as the closest badge's progress.
  return (
    <NavLink
      to="/rewards"
      onClick={refresh}
      className={`btn btn--secondary gift-btn relative h-11 w-11 shrink-0 px-0 ${next ? "gift-btn--near" : ""}`}
      aria-label={words ? `Rewards: ${words}` : "Rewards"}
      title={words || "Rewards"}
      style={next ? ({ "--gift-p": next.share } as React.CSSProperties) : undefined}
    >
      {next && (
        <svg className="gift-ring" viewBox="0 0 48 48" aria-hidden>
          <rect className="gift-ring__track" x="1.5" y="1.5" width="45" height="45" rx="11" pathLength="100" />
          <rect className="gift-ring__fill" x="1.5" y="1.5" width="45" height="45" rx="11" pathLength="100" strokeDasharray={`${next.share * 100} 100`} />
        </svg>
      )}
      <Gift size={20} weight={n > 0 ? "fill" : "regular"} style={n > 0 || next ? { color: "var(--p-accent)" } : undefined} aria-hidden />
      {n > 0 && (
        <span className="gift-bubble num" aria-hidden>
          {n > 9 ? "9+" : n}
        </span>
      )}
      {next && (
        <span className="gift-pct num" aria-hidden>
          {pct}%
        </span>
      )}
    </NavLink>
  );
}

/** On every page but the faucet's: a wallet with no SOL or no pUSDC is pointed at the faucet. */
function EmptyWalletBanner() {
  const actor = useActor();
  const { sol: lamports, cash } = useBalances();
  const loc = useLocation();
  if (!HAS_FAUCET || !actor.address || loc.pathname === "/faucet") return null;
  const missing = [lamports === 0 ? "devnet SOL" : null, cash === 0 ? CASH : null].filter(Boolean);
  if (missing.length === 0) return null;
  return (
    <div className="border-b border-line" style={{ background: "color-mix(in oklab, var(--p-accent) 10%, var(--p-bg))" }} role="status">
      <div className="wrap flex flex-wrap items-center gap-x-4 gap-y-2 py-3 text-[15px]">
        <Drop size={18} aria-hidden style={{ color: "var(--p-accent)" }} />
        <span>
          Your wallet has no {missing.join(" and no ")} yet, so it can't trade.
        </span>
        <Link to="/faucet" className="btn btn--primary btn--sm ml-auto">
          Go to the Faucet
        </Link>
      </div>
    </div>
  );
}

function WalletButton({ compact = false }: { compact?: boolean }) {
  const actor = useActor();
  const { confirm } = useDialog();
  if (!actor.address) {
    return (
      <button type="button" className={`btn btn--primary${compact ? " btn--sm" : ""}`} onClick={actor.connect}>
        <Wallet size={18} aria-hidden /> Connect wallet
      </button>
    );
  }
  return (
    <button
      type="button"
      className={`btn btn--secondary${compact ? " btn--sm" : ""}`}
      title={actor.address}
      onClick={async () => {
        if (actor.demo) return;
        if (await confirm({ title: "Disconnect this wallet?", body: `${actor.walletName ?? "Wallet"} ${shortAddr(actor.address!)}. You can keep browsing without one.`, confirmLabel: "Disconnect" }))
          actor.disconnect();
      }}
    >
      <span className="h-2 w-2 rounded-full" style={{ background: "var(--yes)" }} aria-hidden />
      <span className="num text-[14px]">{actor.demo ? "Demo wallet" : shortAddr(actor.address)}</span>
      {!actor.demo && <SignOut size={16} aria-hidden />}
    </button>
  );
}

export function Layout() {
  const actor = useActor();
  const [menu, setMenu] = useState(false);
  const loc = useLocation();
  const toggle = useRef<HTMLButtonElement>(null);
  const navRef = useRef<HTMLElement>(null);
  // The page links and the Protocol menu, as many as the row has room for.
  const items = NAV.length + 1;
  const fit = useFit(navRef, items, 24);
  const allFit = fit >= items;
  // Updates on Portfolio while its link is in the menu: a dot on the menu button.
  const { updates } = usePortfolioUpdates();
  const portfolioHidden = NAV.findIndex(([to]) => to === "/portfolio") >= fit;
  useEffect(() => {
    if (allFit) setMenu(false);
  }, [allFit]);
  useEffect(() => {
    setMenu(false);
    window.scrollTo(0, 0);
  }, [loc.pathname]);

  // The open menu sheet: Escape closes it and the page behind stays put. (It
  // closes itself once the row has room for every item, above.)
  useEffect(() => {
    if (!menu) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || document.querySelector("[aria-modal='true']")) return;
      setMenu(false);
      toggle.current?.focus();
    };
    document.documentElement.classList.add("modal-open");
    document.addEventListener("keydown", onKey);
    return () => {
      document.documentElement.classList.remove("modal-open");
      document.removeEventListener("keydown", onKey);
    };
  }, [menu]);

  return (
    <div className="flex min-h-screen flex-col">
      <header className="fixed inset-x-0 top-0 z-20 h-[72px] border-b border-line max-sm:h-[56px]" style={{ background: "var(--p-bg)" }}>
        {/*
          One row that never wraps. The menu button and everything on the right
          never shrink; only the logo's name may (it truncates before anything
          is pushed off screen). On a phone with a wallet connected, the time
          zone switch shows just its clock, so the name keeps its room. The page links take the room left over: those
          that don't fit drop off from the right, and the menu button (shown
          whenever one is hidden) has them all.
        */}
        <div className="wrap flex h-full items-center gap-3 max-[399px]:gap-2 sm:gap-6">
          <a
            href="#/"
            onClick={(e) => {
              e.preventDefault();
              const main = document.getElementById("top");
              main?.focus();
              scrollToSection("top", false);
            }}
            className="sr-only focus:not-sr-only focus:absolute focus:left-4 focus:top-3 focus:z-50 focus:rounded-sm focus:bg-accent focus:px-3 focus:py-2 focus:text-ground">
            Skip to content
          </a>
          <Logo />
          <ClusterPill className="max-[359px]:hidden" />
          <nav ref={navRef} className="relative hidden min-w-0 flex-1 basis-0 items-center gap-6 sm:flex" aria-label="Main">
            {NAV.map(([to, label], i) => (
              <NavLink key={to} to={to} end={to === "/"} className={`navlink shrink-0 whitespace-nowrap ${i < fit ? "" : offRow}`} aria-hidden={i < fit ? undefined : true} tabIndex={i < fit ? undefined : -1}>
                <NavLabel to={to} label={label} />
              </NavLink>
            ))}
            <div className={`shrink-0 ${NAV.length < fit ? "" : offRow}`} aria-hidden={NAV.length < fit ? undefined : true} inert={NAV.length < fit ? undefined : true}>
              <ProtocolMenu />
            </div>
          </nav>
          <div className="ml-auto flex shrink-0 items-center gap-2 max-[399px]:gap-1.5 sm:gap-3">
            <TimeZoneSwitch compact={!!actor.address} />
            <div className="hidden md:block">
              <SourceSwitch compact />
            </div>
            <PortfolioStat />
            {/* Icon buttons (44x44) go before the wallet; the row has room for this one at every width. */}
            <ChecklistButton />
            <RewardsButton />
            <div className="hidden flex-col items-end gap-1.5 sm:flex">
              <WalletButton compact />
              <BalancesLine />
            </div>
            <button
              ref={toggle}
              type="button"
              className={`btn btn--secondary relative h-11 w-11 shrink-0 px-0 ${allFit ? "hidden" : ""}`}
              aria-label={menu ? "Close menu" : portfolioHidden && updatesWords(updates) ? `Open menu (Portfolio: ${updatesWords(updates)})` : "Open menu"}
              aria-expanded={menu}
              aria-controls="menu-sheet"
              onClick={() => setMenu((m) => !m)}
            >
              {menu ? <X size={20} aria-hidden /> : <List size={20} aria-hidden />}
              {!menu && portfolioHidden && updates && updates.count > 0 && <span className={`menu-dot ${updates.redeem.length ? "menu-dot--money" : ""}`} aria-hidden data-testid="menu-dot" />}
            </button>
          </div>
        </div>
      </header>

      {menu && (
        <div id="menu-sheet" className="fixed inset-0 top-[56px] z-20 overflow-y-auto overscroll-contain sm:top-[72px]" style={{ background: "var(--p-bg)" }}>
          <nav className="wrap grid py-4" aria-label="Main">
            {NAV.map(([to, label]) => (
              <NavLink key={to} to={to} end={to === "/"} className="sheet-link">
                <NavLabel to={to} label={label} />
              </NavLink>
            ))}
            {HAS_FAUCET && (
              <button
                type="button"
                className="sheet-link w-full cursor-pointer bg-transparent text-left"
                style={{ border: 0, borderBottom: "1px solid var(--line)", fontFamily: "inherit" }}
                data-testid="sheet-start-here"
                onClick={() => {
                  setMenu(false);
                  openChecklist();
                }}
              >
                Start here: what to try
              </button>
            )}
            <p className="label mt-7 pb-1" id="sheet-protocol">
              Protocol
            </p>
            <ul className="grid" aria-labelledby="sheet-protocol">
              {PROTOCOL.map((p) => (
                <li key={p.to}>
                  <NavLink to={p.to} className="sheet-link gap-3">
                    <span className="text-muted">{p.icon}</span>
                    {p.label}
                  </NavLink>
                </li>
              ))}
            </ul>
            <div className="mt-6 grid gap-3">
              <ClusterPill className="justify-self-start min-[360px]:hidden" />
              <SourceSwitch />
              <WalletButton />
              <BalancesLine className="justify-center text-[15px]" />
            </div>
          </nav>
        </div>
      )}

      <main id="top" tabIndex={-1} className="flex-1 outline-none pt-[72px] max-sm:pt-[56px]">
        <EmptyWalletBanner />
        <WelcomeModal />
        <Outlet />
      </main>

      <footer className="mt-24 border-t border-line" style={{ background: "#0f0d0b" }}>
        <div className="wrap grid gap-10 py-14 md:grid-cols-12">
          <div className="md:col-span-5">
            <Logo />
            <p className="mt-4 max-w-[46ch] text-soft">
              A decentralized prediction-market protocol on Solana. Outcomes are settled by on-chain code; the program has no admin key.
            </p>
            <DonateButton />
          </div>
          <div className="md:col-span-3 md:col-start-7">
            <h3 className="text-[16px] text-muted">Use it</h3>
            <ul className="mt-3 grid gap-2">
              {FOOTER_USE.map(([to, label]) => (
                <li key={to}>
                  <Link className="link" to={to}>
                    {label}
                  </Link>
                </li>
              ))}
            </ul>
          </div>
          <div className="md:col-span-3">
            <h3 className="text-[16px] text-muted">Check it</h3>
            <ul className="mt-3 grid gap-2">
              <li>
                <Link className="link" to="/whitepaper">
                  White paper
                </Link>
              </li>
              <li>
                <a className="link" href="https://github.com/metavert-io/predicant" target="_blank" rel="noreferrer">
                  Source code
                </a>
              </li>
              <li>
                <a className="link" href={explorerUrl("address", PROGRAM_ID.toBase58())} target="_blank" rel="noreferrer">
                  Program on Solana Explorer
                </a>
              </li>
              <li>
                <a className="link" href="https://github.com/metavert-io/predicant/blob/main/SECURITY.md" target="_blank" rel="noreferrer">
                  Security policy
                </a>
              </li>
              <li>
                <Link className="link" to="/policy">
                  Which markets we list
                </Link>
              </li>
              <li>
                <Link className="link" to="/pilot">
                  Pilot stats
                </Link>
              </li>
            </ul>
          </div>
        </div>
        <div className="wrap flex flex-wrap items-center justify-between gap-x-6 gap-y-3 border-t border-line py-5 text-[13px] text-muted">
          <ul className="flex flex-wrap items-center gap-x-5 gap-y-2">
            <li>
              <a className="link text-soft" href="https://metavert.io" {...EXT}>
                © 2026 Metavert LLC
              </a>
            </li>
            <li>
              <a className="link text-soft" href="https://metavert.io/privacy-policy" {...EXT}>
                Privacy policy
              </a>
            </li>
            <li>
              <a className="link text-soft" href="https://metavert.io/terms-of-service" {...EXT}>
                Terms of service
              </a>
            </li>
            <li>
              <Link className="link text-soft" to="/disclaimer">
                Disclaimer
              </Link>
            </li>
            <li>MIT licence</li>
          </ul>
          <span>{config.mock ? "Demo data. Nothing on this page touches Solana." : `Hackathon build on ${config.cluster}. Unaudited. ${CASH} and devnet SOL have no value.`}</span>
        </div>
      </footer>
    </div>
  );
}
