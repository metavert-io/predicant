// Health report fixtures shared by the health tests.

/** What the live gateway answered on 2026-12-04, before the monitoring sections were deployed (trimmed). */
export const OLDER_GATEWAY = {
  now: 1796399443,
  ok: true,
  issues: [],
  rpc: {
    plan: { name: "Helius Developer", credits_month: 10000000 },
    last_hour: { calls: 8439, credits: 2739, limited: 0 },
    last_24h: { calls: 8439, credits: 2739, limited: 0 },
    measured_secs: 2700,
    projected_month_credits: 2544000,
    series: [{ ts: 1796398800, credits: 312 }],
    by_process: [{ name: "gateway", last_hour: { calls: 5236, credits: 2739, limited: 0 }, last_24h: { calls: 5236, credits: 2739, limited: 0 }, by_method: [{ method: "getMultipleAccounts", calls: 893, credits: 893 }] }],
    pricing: "Helius: 10 credits for getProgramAccounts, 1 for every other call.",
  },
  processes: [
    { name: "gateway", pubkey: null, started_ts: 1796396672, updated_ts: 1796399443, reporting: true, last_ok_ts: 1796399438, last_error_ts: null, last_error: null },
    { name: "keeper", pubkey: "FFAR7S8WVe4zYyMMVKutpecTcqVZ1FN1PqEErwdRh1X", started_ts: 1796396667, updated_ts: 1796399427, reporting: true, last_ok_ts: 1796399389, last_error_ts: null, last_error: null },
  ],
  chain: { slot: 529434327, indexed_slot: 529434327, lag_slots: 0, chain_ts: 1796399438 },
  markets: { overdue: [], missing_readings: [] },
  wallets: [{ label: "keeper", address: "FFAR7S8WVe4zYyMMVKutpecTcqVZ1FN1PqEErwdRh1X", sol: 1.8257946, low_sol: 0.5 }],
  reports_configured: true,
};
