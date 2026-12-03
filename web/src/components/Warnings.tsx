import { Info, ShieldWarning, Warning, WarningOctagon } from "@phosphor-icons/react";
import { useMemo } from "react";
import { config } from "../lib/config";
import { useLoad } from "../lib/data";
import type { MarketView, WitnessView } from "../lib/types";
import { marketWarnings, Severity, solPriceFrom, WarningView, worst } from "../lib/warnings";

export const SEVERITY_COLOR: Record<Severity, string> = {
  serious: "var(--no)",
  caution: "var(--p-accent)",
  info: "var(--p-muted)",
};

const SEVERITY_LABEL: Record<Severity, string> = { serious: "Serious", caution: "Caution", info: "Good to know" };

function SeverityIcon({ s, size = 18 }: { s: Severity; size?: number }) {
  const props = { size, className: "mt-0.5 shrink-0", style: { color: SEVERITY_COLOR[s] }, "aria-hidden": true } as const;
  return s === "serious" ? <WarningOctagon {...props} /> : s === "caution" ? <Warning {...props} /> : <Info {...props} />;
}

/**
 * The witness registry and the SOL price, loaded once for the warnings of
 * any number of markets (both are only needed for web-proof markets).
 */
export function useWarningInputs(needed: boolean): { witnesses: WitnessView[] | null; solPrice: number | null } {
  const witnesses = useLoad(needed ? (s) => s.witnesses() : null, [needed], { refreshMs: 120_000 });
  const feeds = useLoad(needed ? (s) => s.feeds() : null, [needed], { refreshMs: 120_000 });
  return { witnesses: witnesses.data, solPrice: solPriceFrom(feeds.data) };
}

/** A market's warnings, computed the same way whatever the data source. */
export function useMarketWarnings(m: MarketView): WarningView[] {
  const { witnesses, solPrice } = useWarningInputs(m.rule_kind === "web_proof");
  return useMemo(() => marketWarnings(m, { witnesses, solPrice }), [m, witnesses, solPrice]);
}

/** The market page's panel: every warning, most serious first, in plain words. */
export function WarningsPanel({ m }: { m: MarketView }) {
  const ws = useMarketWarnings(m);
  if (!ws.length) return null;
  const top = worst(ws)!;
  const serious = ws.filter((w) => w.severity === "serious").length;
  return (
    <section className="card p-5 sm:p-6" aria-labelledby="warnings" style={top === "serious" ? { borderColor: "color-mix(in oklab, var(--no) 45%, var(--line))" } : undefined}>
      <div className="flex items-center gap-2">
        <ShieldWarning size={22} style={{ color: SEVERITY_COLOR[top] }} aria-hidden />
        <h2 id="warnings" className="text-[24px]">
          Before you trade
        </h2>
      </div>
      <p className="mt-3 text-[16px] leading-relaxed text-soft">
        {serious > 0
          ? `This market has ${serious === 1 ? "a serious weakness" : `${serious} serious weaknesses`}, so ${
              config.cluster === "mainnet-beta" ? "this app doesn't list it by default" : "on mainnet this app wouldn't list it by default"
            }. It still trades and settles exactly by its rule.`
          : "What this market's design means for you. None of it changes how it settles: that follows from its rule alone."}
      </p>
      <ul className="mt-4 grid gap-3 border-t border-line pt-4">
        {ws.map((w) => (
          <li key={w.code} className="flex gap-3">
            <SeverityIcon s={w.severity} />
            <span className="text-[15px] leading-relaxed">
              <span className="text-[13px] font-medium" style={{ color: SEVERITY_COLOR[w.severity] }}>
                {SEVERITY_LABEL[w.severity]}
              </span>
              <span className="block text-soft">{w.text}</span>
            </span>
          </li>
        ))}
      </ul>
      <p className="mt-4 text-[13px] text-muted">
        Warnings come from the market's rule and its witnesses' public records. Predicant is open: other apps may list any market.
      </p>
    </section>
  );
}

/** A compact badge for list cards: shown only for serious warnings. */
export function SeriousBadge({ ws }: { ws: WarningView[] }) {
  const serious = ws.filter((w) => w.severity === "serious");
  if (!serious.length) return null;
  return (
    <span
      className="inline-flex items-center gap-1.5 rounded-sm px-2 py-1 text-[12px] font-medium"
      style={{ color: "var(--no)", background: "color-mix(in oklab, var(--no) 12%, transparent)" }}
      title={serious.map((w) => w.text).join("\n")}
    >
      <WarningOctagon size={13} aria-hidden />
      {serious.length === 1 ? "Serious warning" : `${serious.length} serious warnings`}
    </span>
  );
}
