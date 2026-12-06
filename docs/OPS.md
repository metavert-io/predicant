# What the bots report: `ops` and events

The long-running processes on the deployment (keeper, market maker, price-market seeder,
witness, swarm and gateway) each write a health report, `$PREDICANT_HEALTH_DIR/<name>.json`, every minute
(`crates/predicant-sdk/src/health.rs`; the swarm's is `web/tools/agent/swarm/health.ts`).
Next to the RPC counts and last pass it carries an `ops` object: what the process did and
what went wrong. Things worth a record also go, one JSON line each, into
`$PREDICANT_HEALTH_DIR/<name>.events.jsonl`, which the gateway takes into its event log.

The gateway passes `ops` through unchanged as `processes[].ops` in `GET /v1/health/detail`.
This page is the contract for the Health page.

Process names: `keeper`, `market-maker`, `seeder`, `witness`, `swarm`, `warp` (and `gateway`, which
writes its own report).

## Rules for everything below

- **No extra RPC calls.** Everything is counted from work the process already does.
- **Bounded.** Hourly counts cover the last 24 hours. Any map keyed by something
  open-ended (causes, hosts, witnesses, streaks, keys within a group) holds at most 32
  entries (hosts 64); when full, the entry seen longest ago makes room (in hourly groups,
  extra keys are added to `other`). Latency percentiles come from the last 200 samples.
- **Scrubbed.** Every message (examples, last errors, event `msg`) has each URL cut to its
  scheme and host (`https://devnet.helius-rpc.com/…`: an RPC URL carries its key in the
  query or path), `api-key=`, `token=`, `key=`, `secret=` and `password=` values replaced
  by `***`, control characters turned into spaces, and at most 300 characters. Wallet and
  market addresses are public and appear as they are.
- Times are unix seconds. Counts per "hour" are the last 60 minutes; per "day" the hour
  buckets of the last 24 hours.

## Causes

A failed send (and other failures) is grouped by cause, a short key:

- **The program's error name** for a custom program error, from the IDL
  (`web/src/idl/predicant.json`), e.g. `BatchNotReady`, `StatementTooOld`, and Anchor's
  common framework errors (`AccountNotInitialized`, `ConstraintSeeds`, ...). The log's
  `Error Code:` is used when present, else the code in `custom program error: 0x…` or
  `{"Custom": n}`. Unknown codes: `custom_error_<n>` (code 1, the token program's, is
  `insufficient_funds`).
- **Common causes** (Rust and the swarm alike): `blockhash_not_found`, `blockhash_expired`,
  `insufficient_funds`, `insufficient_funds_for_rent`, `fee_payer_empty` (the payer has no
  SOL at all), `rate_limited` (RPC 429), `not_confirmed` (sent but not confirmed in time),
  `already_processed`, `tx_too_large`, `node_unhealthy`, `simulation_failed`, `timeout`,
  `transport`, `rpc_error_<code>`, `rpc_decode`, `sign`, `tx_failed` (failed on chain with
  a non-custom error), `other`.
- **The swarm's own refusals**: `mandate_budget` (the order needs more than the mandate's
  budget has left), `mandate_expired`, `mandate_not_approved`, `mandate_program`,
  `no_mandate`, `no_wallet`, `order_too_small`, `budget_below_fee`, `no_fill`, and
  `gateway` (the gateway's MCP tools failed).

## The `ops` object

Every process's `ops` has the same common part:

```json
{
  "v": 1,
  "hours": [
    {"ts": 1765000800, "sent": {"clear": 4, "deliver": 9}, "failed": {"deliver": 1},
     "refused": {"unprofitable": 12}, "skipped": {"no_edge": 40}, "timeouts": {"web": 1}}
  ],
  "last_ok": {"clear": 1765003012, "deliver": 1765003015},
  "failures": {
    "blockhash_not_found": {"hour": 2, "day": 5, "last_ts": 1765002990,
      "example": "RPC error -32002: Transaction simulation failed: Blockhash not found",
      "action": "deliver", "market": "7xKX…"}
  },
  "stuck": [
    {"key": "7xKX…:reading", "cause": "StatementTooOld", "streak": 4, "since": 1765001000,
     "last_ts": 1765002000, "example": "…", "market": "7xKX…", "action": "reading"}
  ]
}
```

- `v`: the shape's version (1).
- `hours`: oldest first, one object per hour with anything counted (hours with nothing are
  left out). `ts` is the hour's start; every other field is a group of counts by key. The
  groups each process uses are listed below.
- `last_ok`: when each action last went through (sent and confirmed).
- `failures`: by cause, causes with nothing in the last day left out. `example` is the
  last failure's message; `action` and `market` (optional) are the last failure's.
- `stuck`: things failing **the same way three times or more in a row**, longest streak
  first. Another cause starts a new streak; a success ends it. A streak with no failure
  for a day is dropped. `key` says what is stuck: `<market>:<action>` for the keeper and
  market maker, `pass` for a process whose whole pass keeps failing, the agent's name for
  the swarm.

Then each process adds its own sections.

### keeper

`hours` groups:

| group | keys |
|---|---|
| `sent`, `failed` | the action: `clear`, `deliver`, `close_batch`, `reading` (a Pyth update posted as a price market's reading), `settle`, `observe` (an on-chain value read for a supply or balance market), `web_evidence`, `challenge`, `pay_witness`; `failed` also has `read_market` (the market's accounts couldn't be read), `ask_witnesses` (asking failed outright) and `pass` |
| `refused` | why the keeper wouldn't send (`bots::Verdict`): `unprofitable`, `pays_others_rent`, `over_budget` |
| `timeouts` | `chain` (a market's on-chain work passed its 20 s deadline), `deferred` (a batch-lane pass ran out of time before starting some work, left for the next pass), `web` (its witnesses passed the web deadline; the market backs off), `history` (a reading from the past passed its 60 s deadline; the market backs off) |
| `witness_failed` | `keeper`: witnesses that gave no reading when asked |
| `disagreements` | `witnesses`: readings of one source that disagree |

Sections:

```json
"witnesses": {"0x12ab…": {"asked": 40, "answered": 38, "failed": 2, "last_ok_ts": 1765003000,
                          "last_error_ts": 1765002000, "last_error": "…: HTTP 503: the witness is busy"}},
"backoff": {"markets": 1, "max_strikes": 3,
            "slowest": [{"market": "9pQ…", "strikes": 3, "next_try_ts": 1765003300}]},
"late_readings": [{"market": "7xKX…", "reading": 1, "due_ts": 1765002030, "missed": false,
                   "why": "the Pyth feed account has no update at or after the reading time (newest 95 s before it)"}]
```

- `lanes`: how the keeper's two lanes (docs/ARCHITECTURE.md, "Keepers") are going.
  Each has `last_ms` (the last pass, in milliseconds), `last_ts` (when it ended),
  `max_ms_10m` and `passes_10m` (the slowest pass and the number of passes in the last
  ten minutes) and `running_since_ts` (when the pass under way started, or null), plus
  the last pass's counts. The batch lane (`batch`): `markets` (opened markets scanned),
  `work_markets` (markets with any on-chain work), `batch_markets` (with batches to
  clear, deliver or close), `reading_markets`, `settle_markets`, `transactions`
  (planned, deliveries after a clear in the same pass not included), `timed_out`
  (markets whose work passed its deadline) and `deferred` (transactions left for the
  next pass). The slow lane (`slow`): `web_markets` (web markets due to be asked),
  `web_waiting` (not before their `observe_after`), `web_over` (grace period over
  without a claim), `web_backoff`, `history_markets` (price markets needing a reading
  from the past) and `history_backoff`. Counts that are zero are left out. The keeper's
  `last_ok_ts` (and the gateway's `process_stuck`) follow the batch lane; the gateway's
  health shows a warning, `keeper_slow_lane`, when a slow-lane pass has run, or none has
  finished, for 15 minutes.

```json
"lanes": {
  "batch": {"last_ms": 1840, "last_ts": 1765003010, "max_ms_10m": 4120, "passes_10m": 190,
            "running_since_ts": null, "markets": 132, "work_markets": 9, "batch_markets": 8,
            "transactions": 23, "timed_out": 0, "deferred": 0},
  "slow": {"last_ms": 9300, "last_ts": 1765003001, "max_ms_10m": 12000, "passes_10m": 61,
           "running_since_ts": 1765003004, "web_markets": 16, "web_waiting": 68}
}
```

- `witnesses`: what the keeper saw of each witness it asked (by 0x address).
- `backoff`: web markets waiting longer between tries because their witnesses keep
  running out of time (`bots::Backoff`); at most the five slowest are listed.
- `late_readings`: unsettled price markets whose readings (0 at close, 1 at close + 30 s,
  2 at close + 60 s) are more than 120 s overdue, at most ten, oldest first. `missed`:
  the reading window has closed, so the market will settle INVALID. `why` is the keeper's
  own last refusal or failed send for the market's reading if it had one, else what the
  Pyth feed account shows.

### market-maker

`hours` groups: `sent` and `failed` with `order` (and `pass`); `skipped` with why a market
was passed over: `creator_not_listed`, `other_collateral`, `order_fee_too_high`,
`trading_fee_too_high`, `price_too_old` (`bots::mm_refuses`), and `closing`, `no_price`,
`price_uncertain` (the Pyth confidence band is too wide), `own_order_pending`, `no_edge`,
`fees_eat_edge`, `exposure_cap`. No sections of its own.

### seeder

The price-market seeder (`predicant seed-prices --loop`, docs/ARCHITECTURE.md), one pass an
hour. The gateway reports it stuck when no pass has finished in three hours and ten minutes.

`hours` groups: `sent` and `failed` with `create_market` (the four steps of `create price`),
`open_market` (finishing one of its markets a pass left unopened) and `withdraw` (from a settled
market); `failed` also has `pass`. `skipped` with why a planned market wasn't made: `exists`
(the same feed, comparison, level and close is on chain), `near_existing` (one within
`--min-gap-pct` of the price), `lopsided` (the price is already past the level),
`daily_limit`, `recent_pass` (markets made less than an hour ago, after a restart),
`low_sol`, `low_collateral`, and `stale_price` (a feed's Pyth account more than 120 s old).

Section:

```json
"seeder": {"last_pass_ts": 1765003000, "created_24h": 6, "max_per_day": 8, "limit": "daily_limit",
           "sol": 1.41, "collateral": 99720.5,
           "closes": {"daily": {"close_ts": 1765141200, "close": "2026-12-07 21:00:00 UTC"}, "weekly": {…}, "monthly": {…}}}
```

### witness

`hours` groups: `attested` by result (`holds`, `does_not_hold`, `malformed`,
`fetch_failed`); `refused` by reason (`busy`, `host_busy`, `clock`, `refused_url`,
`check_failed`, `too_many_from_caller`, `too_many_for_url`); `fetched` by route (`direct`,
`fallback`).

Sections:

```json
"witnesses": {"0x12ab…": {"index": 1, "attested": 310, "p50_ms": 1250, "p95_ms": 3900, "samples": 200,
                          "refused": {"host_busy": 2}, "last_ok_ts": 1765003000,
                          "last_error_ts": 1765001000, "last_error": "host_busy: the source's host is busy; try again shortly"}},
"sources": {"api.weather.gov": {"requests_hour": 30, "errors_hour": 3, "requests_day": 700, "errors_day": 12,
                                "error_rate_hour": 0.1, "error_rate_day": 0.017, "fallback": 4,
                                "last_ok_ts": 1765003000, "last_error_ts": 1765002500, "last_error": "HTTP 503"}},
"disagreements": {"hour": 0, "day": 1, "last": {"host": "site.api.espn.com", "ts": 1765000000,
                  "reading": {"witness": 2, "result": "holds", "extracted": "21"},
                  "against": [{"witness": 1, "result": "does_not_hold", "extracted": "20"}]}}
```

- `witnesses`: per key in this process, the time from taking a fetch slot to a signed
  reading (p50, p95 over the last 200; it includes waiting for the source host's turn),
  refusals and failures by reason, and the last success.
- `sources`: per source host, every fetch (direct and by the fallback route). An error is
  a failed fetch or an HTTP status of 400 or more. `error_rate_*` is null without requests.
- `disagreements`: two keys of this process read the same URL and check within 120 s
  and got opposite readable results (holds against does not hold). The keeper reports
  disagreements between any market's witnesses (`witness_disagreement` events).

### swarm

`hours` groups: `sent` and `failed` with `order`; `failed` also has `upkeep` (wallet
chores), `tidy` and `tick`; `rescue` with `helped` and `left_alone` (quiet markets a scout
traded, or none could).

`stuck` lists agents (key = agent name, `action` = `order`). Section:

```json
"agents": {"degen-moon": {"last_trade_ts": 1765000000,
                          "last_failure": {"ts": 1765003000, "cause": "mandate_budget",
                                           "msg": "That needs 34.52 USDC but only 34.51 USDC of the budget is left.", "market": "7xKX…"},
                          "streak": 12, "stuck": true, "since": 1765001000}}
```

Every agent that has traded or failed since the swarm started is listed: when it last
placed an order, its last failure, its streak of the same failure (0 after an order),
`stuck` from three on, and when the streak began.

## Events

One JSON object per line, appended to `<name>.events.jsonl`:

```json
{"ts": 1765003000, "kind": "send_failed", "level": "warn",
 "msg": "deliver failed (blockhash_not_found): RPC error -32002: …",
 "market": "7xKX…", "data": {"action": "deliver", "cause": "blockhash_not_found", "streak": 1}}
```

`market` and `data` are optional. The same event (kind, market and message with digits
removed) is written at most once in ten minutes; the next one after that carries
`data.repeats`, how many were held back. The file is created with mode 666 so the gateway
(another user) can truncate it after reading; a file past 4 MB is moved to
`<name>.events.jsonl.1` and a new one started. Helpers: `health::event(kind, level, msg,
market, data)` in Rust, `event(kind, level, msg, market, data)` in the swarm's health.ts.

| kind | level | from | when |
|---|---|---|---|
| `send_failed` | warn | keeper, market maker, seeder, swarm | a send failed; `data`: `action`, `cause`, `streak` (swarm: `agent`) |
| `stuck` | error | keeper, market maker, seeder | the same action on a market failed the same way three times in a row |
| `agent_stuck` | error | swarm | an agent failed the same way three times in a row; `data`: `agent`, `cause`, `streak` |
| `agent_recovered` | info | swarm | a stuck agent placed an order again |
| `pass_failed` | warn, error from the third in a row | keeper, market maker, seeder | a whole pass failed (its first read, usually) |
| `keeper_refused` | warn (sponsored market or over budget), else info | keeper | the keeper won't post a reading, settle or read an on-chain value; `data`: `action`, `reason` |
| `over_budget` | warn | keeper | the SOL budget ran out in a pass |
| `reading_posted` | info | keeper | a Pyth update was posted as a price market's reading |
| `reading_late` | warn | keeper | a reading is 120 s overdue (once per market and reading), with why |
| `readings_missed` | error | keeper | a reading's window closed without it (once per market), with why |
| `reading_recovered` | info | keeper | a reading's update was taken from the past (Hermes or the chain's history); `data`: `reading`, `moment`, `source`, and for the chain `publish_time`, `canonical`, `rpc_calls`, `transaction` |
| `history_failed` | warn, error when final | keeper | neither Hermes nor the chain's history could supply a reading's update (once per market and reading); `data`: `reading`, `moment`, `why`, `will_retry` |
| `settled` | info | keeper | the keeper settled a market |
| `evidence_posted` | info | keeper | web evidence posted for a claim |
| `challenged` | warn | keeper | a posted web claim was challenged |
| `chain_timeout` | warn | keeper | a market's on-chain work passed its deadline |
| `witness_timeout` | warn | keeper | a market's witnesses passed the web deadline; `data`: `wait_secs`, `strikes` |
| `history_timeout` | warn | keeper | taking a price market's reading from the past passed its 60 s deadline; `data`: `wait_secs`, `strikes` |
| `witness_failed` | warn | keeper | a witness gave no reading when asked; `data`: `witness`, `source` |
| `witness_disagreement` | warn | keeper | a market's witnesses read one source both ways; `data`: `source`, `holds`, `does_not_hold` |
| `witness_refused` | warn | witness | the witness refused this machine's own request (the keeper's); `data`: `witness`, `reason` |
| `source_failed` | warn | witness | a source host started failing (the first error after a success); `data`: `host` |
| `source_disagreement` | warn | witness | keys of this process read one page both ways (see `disagreements`) |
| `check_failed` | error | witness | the check engine failed on a page |
| `market_seeded` | info | seeder | it created a price market; `data`: `feed`, `side`, `level`, `close_ts`, `horizon`, `lamports` (SOL it cost) |
| `seeder_paused` | warn | seeder | it stopped creating: the wallet is at its SOL floor or short of collateral; `data`: `reason` (`low_sol`, `low_collateral`), `lamports`, `collateral` |
| `withdrawn` | info | seeder | it withdrew a settled market's leftover collateral; `data`: `amount` (base units) |
| `treasury_low` | warn | swarm | agent setup is waiting for SOL; `data`: `treasury`, `waiting` |
| `warp_up` | info | warp | the WARP route passes traffic again (or for the first time); `msg` names the endpoint |
| `warp_down` | warn | warp | the WARP route stopped passing traffic |
| `warp_endpoint` | warn | warp | nothing passed through one endpoint for `WARP_FAIL_SECS`; trying the next |
| `warp_register` | warn | warp | every endpoint failed: registering a new WARP device |
| `warp_register_failed` | error | warp | registering a WARP device failed (Cloudflare's error line, keys masked) |

## The WARP route: `warp`

With `WARP_ENABLE=1` the witnesses and the gateway's context fetcher reach sites that refuse
the server's address (ESPN) through a Cloudflare WARP tunnel: wireproxy, a SOCKS5 proxy on
127.0.0.1:40000, run by `scripts/warp-supervisor.sh` as the witness user. The supervisor
writes `warp.json` like the other reports (no RPC calls; `last_ok_ts` is the last check that
passed) and logs every change as `warp: ...` lines under the `wireproxy` process
(`/v1/ops/logs?process=wireproxy`).

Every `WARP_CHECK_SECS` (60; `WARP_TRY_SECS`, 15, while failing) it opens a TCP connection
through the proxy to `WARP_PROBE_TARGET` (1.1.1.1:443): the proxy answers only once the
connection went through the tunnel. When nothing has passed for `WARP_FAIL_SECS` (180) it
starts wireproxy with the next of `WARP_ENDPOINTS` (the profile's own, then 162.159.192.1:2408,
162.159.193.1:2408, ports 500, 4500 and 1701, then IPv6). When all have failed it registers a
new device, waiting `WARP_BACKOFF` seconds first (0, 300, 600, then 1800 each time; a working
tunnel resets it) and keeping the current one running meanwhile in case it recovers.

`ops`:

```json
{"state": "healthy", "endpoint": "162.159.192.1:500", "since_ts": 1796518000,
 "last_handshake_ts": 1796571000, "endpoints_tried": 0, "endpoints": 7, "registrations": 1,
 "next_registration_ts": null, "socks": "127.0.0.1:40000"}
```

`state` is `starting`, `healthy`, `failing` (trying endpoints), `waiting` (every endpoint
failed; a new device is registered at `next_registration_ts`) or `unregistered` (no device
yet). `since_ts` is when the tunnel last stopped working. `/v1/health/detail` raises
`warp_down` (area `witnesses`): a warning after 5 minutes without traffic or when the report
goes stale, critical after 30 minutes.
