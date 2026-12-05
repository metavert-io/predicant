/** Operator wallets: SOL balances, the warning line, and how long each lasts at its last day's spending. */
import { ExplorerLink } from "../bits";
import { HealthDetail, processName, short, WalletRow } from "../../lib/health";
import { Ok, Panel } from "./parts";

export const sol = (v: number) => `${v.toFixed(v >= 100 ? 0 : 3)} SOL`;

export function runwayWords(w: Pick<WalletRow, "runway">): { text: string; tone: "ok" | "warn" | "bad" | "quiet" } {
  const r = w.runway;
  if (!r) return { text: "", tone: "quiet" };
  if (r.burn_sol_per_day == null) return { text: `Measuring its spending (${r.measured_hours} h so far; it takes an hour).`, tone: "quiet" };
  if (r.days_left == null || r.burn_sol_per_day <= 0) return { text: "Spent nothing in the last day.", tone: "ok" };
  const days = r.days_left;
  const left = days >= 100 ? "more than 100 days" : days >= 10 ? `${Math.round(days)} days` : `${days.toFixed(1)} days`;
  return { text: `Spends about ${sol(r.burn_sol_per_day)} a day: ${left} left at that rate.`, tone: days < 1 ? "bad" : days < 3 ? "warn" : "ok" };
}

export function WalletsSection({ h }: { h: HealthDetail }) {
  const low = h.wallets.filter((w) => w.sol != null && w.sol < w.low_sol);
  const short3 = h.wallets.filter((w) => (w.runway?.days_left ?? Infinity) < 3);
  return (
    <div className="grid gap-6 [&>*]:min-w-0">
      <Panel
        id="h-wallets"
        title="Operator wallets"
        note="The SOL the keeper, market maker, faucet and swarm spend on fees and rent. Spending is the last 24 hours' drops in balance, sampled every minute; top-ups are left out."
      >
        {h.wallets.length === 0 ? (
          <p className="text-[15px] text-soft">No wallets are being watched yet; balances appear within a couple of minutes of a restart.</p>
        ) : (
          <>
            {low.length === 0 && short3.length === 0 && (
              <div className="mb-4">
                <Ok>Every wallet is above its warning line and has days of SOL left.</Ok>
              </div>
            )}
            <ul className="grid text-[15px]">
              {h.wallets.map((w) => {
                const isLow = w.sol != null && w.sol < w.low_sol;
                const rw = runwayWords(w);
                return (
                  <li key={w.address} className="grid gap-1 border-t border-line py-3 first:border-t-0 sm:grid-cols-[minmax(0,1fr)_auto] sm:gap-4">
                    <span className="min-w-0">
                      <span className="font-medium">{processName(w.label)}</span>{" "}
                      <ExplorerLink id={w.address}>
                        <span className="num text-[13px] text-muted">{short(w.address)}</span>
                      </ExplorerLink>
                      {rw.text && (
                        <span className={`mt-0.5 block text-[14px] ${rw.tone === "bad" ? "text-no" : rw.tone === "warn" ? "text-accent" : rw.tone === "quiet" ? "text-muted" : "text-soft"}`}>{rw.text}</span>
                      )}
                      {w.runway && w.runway.topped_up_sol > 0 && <span className="block text-[13px] text-muted">Topped up with {sol(w.runway.topped_up_sol)} in the last day.</span>}
                    </span>
                    <span className="sm:text-right">
                      <span className={`num text-[17px] ${isLow ? "text-no" : ""}`}>{w.sol == null ? "–" : sol(w.sol)}</span>
                      <span className="block text-[13px] text-muted">warns under {sol(w.low_sol)}</span>
                    </span>
                  </li>
                );
              })}
            </ul>
          </>
        )}
      </Panel>
    </div>
  );
}
