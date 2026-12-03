// GET /v1/health/detail: the hosted deployment's health (crates/predicant-gateway/src/health.rs).

export interface Issue {
  level: "critical" | "warning";
  area: string;
  text: string;
}

export interface Window {
  calls: number;
  credits: number;
  limited: number;
}

export interface ProcessRpc {
  name: string;
  last_hour: Window;
  last_24h: Window;
  by_method: { method: string; calls: number; credits: number }[];
}

export interface ProcessStatus {
  name: string;
  pubkey: string | null;
  started_ts: number;
  updated_ts: number;
  reporting: boolean;
  last_ok_ts: number | null;
  last_error_ts: number | null;
  last_error: string | null;
}

export interface HealthDetail {
  now: number;
  ok: boolean;
  issues: Issue[];
  rpc: {
    plan: { name: string | null; credits_month: number } | null;
    last_hour: Window;
    last_24h: Window;
    measured_secs: number;
    projected_month_credits: number;
    series: { ts: number; credits: number }[];
    by_process: ProcessRpc[];
    pricing: string;
  };
  processes: ProcessStatus[];
  chain: { slot: number; indexed_slot: number; lag_slots: number; chain_ts: number };
  markets: { overdue: { address: string; title: string; close_ts: number; late_secs: number; invalid_possible: boolean }[] };
  wallets: { label: string; address: string; sol: number | null; low_sol: number }[];
  reports_configured: boolean;
}

/** "42 s", "7 min", "3.2 h", "2 days". */
export function ago(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  if (s < 90) return `${s} s`;
  if (s < 5400) return `${Math.round(s / 60)} min`;
  if (s < 172_800) return `${(s / 3600).toFixed(1)} h`;
  return `${Math.round(s / 86_400)} days`;
}

/** 1234 -> "1,234"; 2_500_000 -> "2.5M"; 48_000 -> "48k". */
export function count(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 10_000_000 ? 0 : 1)}M`;
  if (n >= 100_000) return `${Math.round(n / 1000)}k`;
  return n.toLocaleString("en-US");
}

/** The 24 hours before `now` in 10-minute buckets (missing ones are 0), oldest first. */
export function buckets(series: { ts: number; credits: number }[], now: number): { ts: number; credits: number }[] {
  const end = now - (now % 600);
  const by = new Map(series.map((p) => [p.ts, p.credits]));
  const out: { ts: number; credits: number }[] = [];
  for (let ts = end - 143 * 600; ts <= end; ts += 600) out.push({ ts, credits: by.get(ts) ?? 0 });
  return out;
}

/** Plain names for the reporting processes. */
export const PROCESS_NAMES: Record<string, string> = {
  gateway: "Gateway index",
  keeper: "Keeper",
  "market-maker": "Market maker",
  swarm: "Agent swarm",
};
