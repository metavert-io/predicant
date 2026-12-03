// k6 load test for a Predicant gateway: the web app's polling, the market page, wallet pages,
// unsigned-transaction builds and the WebSocket stream.
//
//   k6 run scripts/load/gateway.js                       # against http://127.0.0.1:14881
//   BASE=http://127.0.0.1:4881 k6 run scripts/load/gateway.js
//
// Run it only against a gateway on this machine (scripts/fullstack/run.sh with
// FULLSTACK_AFTER, or `predicant-gateway serve` on a local validator). Reads like
// /v1/markets/{address} and every /v1/tx build call Solana RPC, so pointed at the hosted
// gateway it would spend the RPC plan's credits; the script refuses non-loopback addresses
// unless LOAD_ALLOW_REMOTE=1. Requests from loopback aren't rate limited, so the numbers
// are the gateway's own.
import http from "k6/http";
import ws from "k6/ws";
import { check, sleep } from "k6";
import { Rate } from "k6/metrics";

const BASE = (__ENV.BASE || "http://127.0.0.1:14881").replace(/\/$/, "");
const host = BASE.replace(/^https?:\/\//, "").split(/[/:]/)[0];
if (!["127.0.0.1", "localhost", "[::1]"].includes(host) && __ENV.LOAD_ALLOW_REMOTE !== "1") {
  throw new Error(`refusing to load-test ${BASE}: not this machine (LOAD_ALLOW_REMOTE=1 to override)`);
}
const WS_BASE = BASE.replace(/^http/, "ws");
const SCALE = Number(__ENV.LOAD_SCALE || 1);
const DURATION = __ENV.LOAD_DURATION || "60s";

const failed = new Rate("failed_requests");

export const options = {
  scenarios: {
    // Visitors on the markets page: the list and the header's totals every few seconds.
    browse: { executor: "constant-vus", vus: Math.ceil(40 * SCALE), duration: DURATION, exec: "browse" },
    // Someone on a market page: the market, its trades and price history.
    market: { executor: "constant-vus", vus: Math.ceil(20 * SCALE), duration: DURATION, exec: "market" },
    // A connected wallet: portfolio history and totals.
    wallet: { executor: "constant-vus", vus: Math.ceil(10 * SCALE), duration: DURATION, exec: "wallet" },
    // Order builds (the ticket asks for an unsigned transaction; each one reads the chain).
    build: { executor: "constant-arrival-rate", rate: Math.ceil(5 * SCALE), timeUnit: "1s", duration: DURATION,
      preAllocatedVUs: 10, exec: "build" },
    // Live updates: clients holding /v1/stream open.
    stream: { executor: "constant-vus", vus: Math.ceil(10 * SCALE), duration: DURATION, exec: "stream" },
  },
  thresholds: {
    failed_requests: ["rate<0.01"],
    "http_req_duration{kind:read}": ["p(95)<250"],
    "http_req_duration{kind:rpc}": ["p(95)<1000"],
    "http_req_duration{kind:build}": ["p(95)<1500"],
    checks: ["rate>0.99"],
  },
};

export function setup() {
  const markets = http.get(`${BASE}/v1/markets`).json("markets") || [];
  if (!markets.length) throw new Error(`${BASE}/v1/markets lists no markets`);
  const trades = http.get(`${BASE}/v1/trades?limit=100`).json();
  const rows = Array.isArray(trades) ? trades : trades.trades || [];
  const wallets = [...new Set(rows.map((t) => t.trader).filter(Boolean))];
  const open = markets.filter((m) => String(m.status).toLowerCase() === "trading").map((m) => m.address);
  console.log(`${markets.length} markets (${open.length} open), ${wallets.length} wallets`);
  return {
    markets: markets.map((m) => m.address),
    open,
    wallets: wallets.length ? wallets : [markets[0].creator],
  };
}

const pick = (xs) => xs[Math.floor(Math.random() * xs.length)];
function get(path, kind) {
  const r = http.get(`${BASE}${path}`, { tags: { kind, name: path.replace(/\/[1-9A-HJ-NP-Za-km-z]{32,44}/g, "/{key}") } });
  failed.add(r.status !== 200);
  check(r, { [`${kind} 200`]: (x) => x.status === 200 });
  return r;
}

export function browse() {
  get("/v1/markets", "read");
  get("/v1/totals", "read");
  get("/v1/health", "read");
  sleep(3);
}

export function market(d) {
  const m = pick(d.markets);
  get(`/v1/markets/${m}`, "rpc");
  get(`/v1/trades?market=${m}&limit=20`, "read");
  get(`/v1/markets/${m}/history`, "read");
  sleep(2);
}

export function wallet(d) {
  const w = pick(d.wallets);
  get(`/v1/history/${w}`, "read");
  get("/v1/totals", "read");
  sleep(5);
}

export function build(d) {
  if (!d.open.length) return;
  const body = JSON.stringify({ owner: pick(d.wallets), market: pick(d.open), side: Math.random() < 0.5 ? "yes" : "no",
    action: "buy", budget: 1_000_000 });
  const r = http.post(`${BASE}/v1/tx/order`, body, { headers: { "content-type": "application/json" }, tags: { kind: "build", name: "/v1/tx/order" } });
  // A build may be refused for the wallet's own reasons (no balance, market closing): that's
  // an answer, not a failure. Only server errors and timeouts count against the gateway.
  failed.add(r.status >= 500 || r.status === 0);
  check(r, { "build answered": (x) => x.status > 0 && x.status < 500 });
}

export function stream() {
  const res = ws.connect(`${WS_BASE}/v1/stream`, {}, (socket) => {
    socket.setTimeout(() => socket.close(), 20_000);
  });
  failed.add(!res || res.status !== 101);
  check(res, { "stream upgraded": (r) => r && r.status === 101 });
}
