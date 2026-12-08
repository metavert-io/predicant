import { ArrowRight, ArrowSquareOut, CheckCircle, Circle, ListChecks, Timer, Wallet, X } from "@phosphor-icons/react";
import { useWallet } from "@solana/wallet-adapter-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { Link, useLocation } from "react-router";
import { useBalances } from "../lib/balances";
import { HAS_FAUCET } from "../lib/cash";
import { config } from "../lib/config";
import { useLoad } from "../lib/data";
import { countdown, doneCount, Done, EXTRAS, FAST_TAG, fastMarkets, FastMarkets, markAutoOpened, markOpened, markVisited, mergeDone, nextStep, OPEN_EVENT, openChecklist, shouldAutoOpen, Step, STEPS, steppedForward, stepsFromFacts, visitedExtras } from "../lib/onboarding";
import { outcomeLabel } from "../lib/marketlist";
import { headline } from "../lib/render";
import { useBadges } from "../lib/useBadges";
import { useActor } from "../lib/wallet";
import { useMyPositions } from "./MyPosition";

/** Wallets to suggest when the browser has none. */
const WALLETS = [
  ["Phantom", "https://phantom.com/download"],
  ["Solflare", "https://solflare.com/download"],
  ["Backpack", "https://backpack.app/download"],
] as const;

/** The current second, ticking while mounted. */
function useNow(): number {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    const t = setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => clearInterval(t);
  }, []);
  return now;
}

/** The five-minute markets, read every 20 s (and when the stream reports a change). */
export function useFastMarkets(): { fast: FastMarkets; ready: boolean } {
  const { data } = useLoad((s) => s.listMarkets({ status: "", tag: FAST_TAG }), [], { refreshMs: 20_000, market: "*" });
  const now = Math.floor(Date.now() / 1000);
  const fast = useMemo(() => fastMarkets(data?.markets, now), [data, Math.floor(now / 5)]);
  return { fast, ready: !!data };
}

/** What this wallet has done so far, and the five-minute market to send it to. */
export function useOnboarding(): { owner: string | null; done: Done; count: number; next: Step | null; fast: FastMarkets; extras: Set<string> } {
  const actor = useActor();
  const owner = actor.address ?? null;
  const { sol, cash } = useBalances();
  const positions = useMyPositions();
  const { view } = useBadges();
  const { fast } = useFastMarkets();
  const loc = useLocation();
  // Markets this wallet created: asked for only once the earlier steps are done.
  const [done, setDone] = useState<Done>(() => mergeDone(owner, stepsFromFacts({ address: owner, sol: null, cash: null, positions: null, badgesOwned: 0, createdMarket: false })));
  const mine = useLoad(owner && done.trade && !done.create ? (s) => s.listMarkets({ status: "", includeHidden: true }) : null, [owner, done.trade, done.create], { refreshMs: 60_000 });
  const created = !!owner && (mine.data?.markets ?? []).some((m) => m.creator === owner);

  useEffect(() => {
    const facts = stepsFromFacts({
      address: owner,
      sol,
      cash,
      positions: positions ? [...positions.values()].map((p) => ({ traded: p.yes > 0 || p.no > 0 || p.cost > 0, settled: p.status === "settled" })) : null,
      badgesOwned: view && view.owner === owner ? view.owned : 0,
      createdMarket: created,
    });
    setDone(mergeDone(owner, facts));
  }, [owner, sol, cash, positions, view, created]);

  const [extras, setExtras] = useState(() => visitedExtras());
  useEffect(() => {
    markVisited(loc.pathname);
    setExtras(visitedExtras());
  }, [loc.pathname]);

  return { owner, done, count: doneCount(done), next: nextStep(done), fast, extras };
}

/** Where a step's link goes: the five-minute market itself when one is trading. */
function stepHref(step: Step, fast: FastMarkets): string {
  if (step.id === "trade" && fast.trading) return `/m/${fast.trading.address}`;
  return step.to;
}

/** The first step, opened up: connect, or what to do with no wallet in this browser. */
function ConnectHelp({ onDone }: { onDone(): void }) {
  const actor = useActor();
  const { wallets } = useWallet();
  const found = wallets.filter((w) => w.readyState === "Installed").map((w) => w.adapter.name);
  if (found.length > 0) {
    return (
      <div className="mt-2">
        <p className="text-[14px] text-soft">
          Found {found.slice(0, 3).join(", ")} in this browser. Connecting only shares your address; nothing is signed until you trade.
        </p>
        <button
          type="button"
          className="btn btn--primary btn--sm mt-3"
          onClick={() => {
            onDone();
            actor.connect();
          }}
        >
          <Wallet size={16} aria-hidden /> Connect wallet
        </button>
      </div>
    );
  }
  return (
    <div className="mt-2" data-testid="no-wallet-help">
      <p className="text-[14px] text-soft">No Solana wallet was found in this browser. Install one (they're free), make a new wallet in it, then come back and connect:</p>
      <p className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-[14px]">
        {WALLETS.map(([name, href]) => (
          <a key={name} className="link inline-flex items-center gap-1" href={href} target="_blank" rel="noopener noreferrer">
            {name} <ArrowSquareOut size={13} aria-hidden />
          </a>
        ))}
      </p>
      <p className="mt-2 text-[14px] text-soft">On a phone, open this site in your wallet app's own browser. Predicant runs on {config.cluster}: use a new wallet, not one that holds real money.</p>
      <button
        type="button"
        className="btn btn--secondary btn--sm mt-3"
        onClick={() => {
          onDone();
          actor.connect();
        }}
      >
        <Wallet size={16} aria-hidden /> I have one: connect
      </button>
    </div>
  );
}

/** "Trading now: closes in 3 min 20 s", "Settling…", or nothing. */
function FastNote({ fast, now }: { fast: FastMarkets; now: number }) {
  if (fast.trading) {
    return (
      <p className="num mt-1 flex items-center gap-1.5 text-[13px]" style={{ color: "var(--p-accent)" }}>
        <Timer size={14} aria-hidden /> Open now: closes in {countdown(fast.trading.close_ts - now) || "a moment"}
      </p>
    );
  }
  return <p className="mt-1 text-[13px] text-muted">The next one opens within a few minutes.</p>;
}

/** The steps as a list (the header's panel and the welcome dialog both show it). */
export function ChecklistSteps({ done, fast, extras, onNavigate, compact = false }: { done: Done; fast: FastMarkets; extras?: Set<string>; onNavigate(): void; compact?: boolean }) {
  const now = useNow();
  const current = nextStep(done);
  return (
    <>
      <ol className="m-0 grid list-none gap-1 p-0" data-testid="checklist-steps">
        {STEPS.map((s) => {
          const isDone = done[s.id];
          const isCurrent = current?.id === s.id;
          return (
            <li key={s.id} className={`grid grid-cols-[24px_1fr] gap-2.5 rounded-md px-2 py-2 ${isCurrent ? "onb-step--current" : ""}`} data-step={s.id} data-done={isDone ? "true" : "false"} aria-current={isCurrent ? "step" : undefined}>
              {isDone ? <CheckCircle size={22} weight="fill" style={{ color: "var(--yes)" }} aria-label="Done" /> : <Circle size={22} className="text-muted" aria-label="Not done yet" />}
              <div className="min-w-0">
                <p className={`text-[15px] leading-snug ${isDone ? "text-soft" : "font-medium"}`}>{s.title}</p>
                {isCurrent && s.id === "connect" ? (
                  <ConnectHelp onDone={onNavigate} />
                ) : (
                  (isCurrent || !compact) &&
                  !isDone && (
                    <>
                      <p className="mt-0.5 text-[14px] text-soft">{s.body}</p>
                      {s.id === "trade" && <FastNote fast={fast} now={now} />}
                      {isCurrent && (
                        <Link to={stepHref(s, fast)} className="btn btn--primary btn--sm mt-2.5" onClick={onNavigate}>
                          {s.action} <ArrowRight size={15} aria-hidden />
                        </Link>
                      )}
                    </>
                  )
                )}
              </div>
            </li>
          );
        })}
      </ol>
      {extras && (
        <div className="hair mt-3 pt-3">
          <p className="label px-2">Go further</p>
          <ul className="m-0 mt-1 grid list-none gap-0.5 p-0">
            {EXTRAS.map((e) => (
              <li key={e.id}>
                <Link to={e.to} className="flex items-center gap-2.5 rounded-md px-2 py-1.5 text-[14px] text-soft no-underline hover:text-ink" onClick={onNavigate} data-done={extras.has(e.id) ? "true" : "false"}>
                  {extras.has(e.id) ? <CheckCircle size={18} weight="fill" style={{ color: "var(--yes)" }} aria-label="Opened" /> : <Circle size={18} className="text-muted" aria-hidden />}
                  {e.title}
                </Link>
              </li>
            ))}
          </ul>
        </div>
      )}
    </>
  );
}

/**
 * Header: the "Start here" checklist. A button with the count of steps done; it
 * opens a panel listing them, the next one opened up. Shown with no wallet too
 * (the first step is connecting one). Off mainnet only: the steps use the faucet.
 */
export function ChecklistButton({ className = "" }: { className?: string }) {
  const { owner, done, count, fast, extras } = useOnboarding();
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const headId = useId();
  const loc = useLocation();

  const show = useCallback(() => {
    setOpen(true);
    markOpened();
  }, []);
  useEffect(() => {
    window.addEventListener(OPEN_EVENT, show);
    return () => window.removeEventListener(OPEN_EVENT, show);
  }, [show]);
  useEffect(() => {
    if (!open) return;
    const key = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    const down = (e: MouseEvent) => {
      if (box.current && !box.current.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("keydown", key);
    window.addEventListener("mousedown", down);
    return () => {
      window.removeEventListener("keydown", key);
      window.removeEventListener("mousedown", down);
    };
  }, [open]);
  useEffect(() => setOpen(false), [loc.pathname]);

  // A new visit opens the checklist by itself, once per browser session, so nobody has to
  // find the button first. Not in the demo build, and not over another dialog.
  const all = count === STEPS.length;
  useEffect(() => {
    if (!HAS_FAUCET || config.mock) return;
    if (!shouldAutoOpen({ pathname: loc.pathname, allDone: all, width: window.innerWidth })) return;
    const t = setTimeout(() => {
      if (document.querySelector("[role='dialog']")) return;
      markAutoOpened();
      show();
    }, 1200);
    return () => clearTimeout(t);
  }, [loc.pathname, all, show]);

  // A step finished just now (an order filled, a market settled, a badge minted): open on the
  // next one, so the visitor never has to look for how to go on.
  const seen = useRef({ owner, count, since: Date.now() });
  useEffect(() => {
    const prev = seen.current;
    const at = Date.now();
    if (owner !== prev.owner) {
      seen.current = { owner, count, since: at };
      return;
    }
    if (count === prev.count) return;
    seen.current = { ...prev, count };
    if (!HAS_FAUCET || config.mock) return;
    if (steppedForward(prev, { owner, count, at, width: window.innerWidth })) show();
  }, [owner, count, show]);

  if (!HAS_FAUCET) return null;
  const words = all ? "Start here: every step done" : `Start here: ${count} of ${STEPS.length} steps done`;
  return (
    <div ref={box} className="max-[1279px]:contents">
      <button
        type="button"
        className={`btn btn--secondary gift-btn relative h-11 w-11 shrink-0 gap-2 px-0 max-[1279px]:hidden min-[1500px]:w-auto min-[1500px]:px-3.5 ${all ? "" : "onb-btn--fresh"} ${className}`}
        aria-label={words}
        aria-expanded={open}
        aria-haspopup="dialog"
        title={words}
        data-testid="checklist-button"
        onClick={() => (open ? setOpen(false) : show())}
      >
        <ListChecks size={20} style={all ? { color: "var(--yes)" } : { color: "var(--p-accent)" }} aria-hidden />
        {!all && (
          <span className="text-[14px] font-medium max-[1499px]:hidden" style={{ color: "var(--p-accent)" }} aria-hidden>
            {count === 0 ? "Start here" : "Next step"}
          </span>
        )}
        <span className="gift-pct num" aria-hidden>
          {count}/{STEPS.length}
        </span>
      </button>
      {open && (
        <div role="dialog" aria-labelledby={headId} className="onb-panel card p-4" data-testid="checklist-panel">
          <div className="flex items-start justify-between gap-3 px-2">
            <div>
              <h2 id={headId} className="text-[20px] leading-tight">
                Start here
              </h2>
              <p className="mt-1 text-[14px] text-soft">{all ? "You've tried all of it. Thank you for testing." : "Six things to try, about fifteen minutes. All on devnet, with test money."}</p>
            </div>
            <button type="button" className="btn btn--secondary btn--sm h-9 w-9 shrink-0 px-0" aria-label="Close" onClick={() => setOpen(false)}>
              <X size={16} aria-hidden />
            </button>
          </div>
          <div className="onb-bar mx-2 mt-3" aria-hidden>
            <span style={{ width: `${(count / STEPS.length) * 100}%` }} />
          </div>
          <div className="mt-3">
            <ChecklistSteps done={done} fast={fast} extras={extras} onNavigate={() => setOpen(false)} compact />
          </div>
        </div>
      )}
    </div>
  );
}

/**
 * Home page, under the hero: the five-minute market (what's open, its countdown,
 * the last result) and the way into the checklist. The market half hides when
 * no five-minute market has been seen, so it never promises one that isn't there.
 */
export function StartHereStrip() {
  const { done, count, fast } = useOnboarding();
  const now = useNow();
  if (!HAS_FAUCET) return null;
  const hasFast = !!(fast.trading || fast.settling.length || fast.last);
  const all = count === STEPS.length;
  return (
    <section className="wrap pb-12" aria-labelledby="start-here-title" data-testid="start-here">
      <div className={`card grid gap-6 p-5 sm:p-6 ${hasFast ? "lg:grid-cols-2" : ""}`}>
        <div>
          <p className="label">New here?</p>
          <h2 id="start-here-title" className="mt-1 text-[22px] leading-tight sm:text-[26px]">
            {hasFast ? "Watch a market settle in about ten minutes" : "Six things to try in fifteen minutes"}
          </h2>
          <p className="mt-2 max-w-[52ch] text-[15px] leading-relaxed text-soft">
            {done.connect ? "" : "Connect a wallet, "}
            {done.connect ? "Get" : "get"} free test money, take a position, and see the program settle it from signed prices with nobody in between. The checklist walks you through it.
          </p>
          <div className="mt-4 flex flex-wrap items-center gap-3">
            <button type="button" className="btn btn--primary" onClick={openChecklist} data-testid="start-here-open">
              <ListChecks size={17} aria-hidden /> {count === 0 ? "Start here" : all ? "See the checklist" : `Continue: ${count} of ${STEPS.length} done`}
            </button>
          </div>
        </div>
        {hasFast && (
          <div className="min-w-0 lg:border-l lg:border-line lg:pl-6" data-testid="fast-market">
            <p className="label">The five-minute market</p>
            {fast.trading ? (
              <>
                <Link to={`/m/${fast.trading.address}`} className="mt-1 block text-[19px] leading-snug text-ink no-underline hover:underline">
                  {headline(fast.trading)}
                </Link>
                <p className="num mt-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-[15px]">
                  <span className="inline-flex items-center gap-1.5" style={{ color: "var(--p-accent)" }}>
                    <Timer size={16} aria-hidden /> Closes in {countdown(fast.trading.close_ts - now) || "a moment"}
                  </span>
                  <span className="text-soft">YES {Math.round(fast.trading.price_yes * 100)}¢</span>
                </p>
                <Link to={`/m/${fast.trading.address}`} className="btn btn--secondary btn--sm mt-3">
                  Take a position <ArrowRight size={15} aria-hidden />
                </Link>
              </>
            ) : (
              <p className="mt-1 text-[16px] text-soft">The next one opens within a few minutes.</p>
            )}
            <ul className="m-0 mt-4 grid list-none gap-1 p-0 text-[14px] text-soft">
              {fast.settling.slice(-1).map((m) => (
                <li key={m.address}>
                  <Link to={`/m/${m.address}`} className="link">
                    {headline(m)}
                  </Link>{" "}
                  has closed: the program is settling it now.
                </li>
              ))}
              {fast.last && (
                <li>
                  <Link to={`/m/${fast.last.address}`} className="link">
                    {headline(fast.last)}
                  </Link>{" "}
                  settled <strong className="text-ink">{outcomeLabel(fast.last)}</strong>, by the program.
                </li>
              )}
              <li>
                <Link to={`/?tag=${FAST_TAG}`} className="link">
                  All five-minute markets
                </Link>
              </li>
            </ul>
          </div>
        )}
      </div>
    </section>
  );
}
