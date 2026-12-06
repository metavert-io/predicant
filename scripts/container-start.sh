#!/bin/sh
# Start the witnesses, the keeper and market-maker bots (when their keys are provided), the
# price-market seeder (when PREDICANT_SEEDER=1), the devnet agent swarm (when SWARM_SEED is
# set) and the gateway, each as its own user.
#
# This script starts as root only to hand each part its own keys and then drop to that part's
# user. Every part runs with no capabilities and no way to regain privileges, and the bots,
# witnesses and swarm get a clean environment holding only the variables they read. A process
# can read another's environment (/proc/<pid>/environ) and files only when it runs as the same
# user, so none of them can read another's keys; only the gateway sees the gateway's secrets.
set -eu

PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH

# Take every key out of the environment before anything starts. These are plain shell
# variables from here on, which child processes don't inherit.
WK="${PREDICANT_WITNESS_KEYS:-${PREDICANT_WITNESS_KEY:-}}"
SW="${SWARM_SEED:-}"
KEEPER_JSON="${KEEPER_KEYPAIR:-}"
MM_JSON="${MM_KEYPAIR:-}"
SEEDER_JSON="${SEEDER_KEYPAIR:-}"
FAUCET_JSON="${FAUCET_KEYPAIR:-}"
ATTESTER_JSON="${PREDICANT_BADGE_ATTESTER_KEYPAIR:-}"
# Pyth's Hermes API key: only the keeper uses it (readings its live feed account moved past).
PYTH_KEY="${PYTH_API_KEY:-}"
# CoinGecko's (free Demo) API key: only the witnesses use it, sent to api.coingecko.com alone.
CG_KEY="${PREDICANT_WITNESS_COINGECKO_KEY:-}"
# A paid CoinGecko key (wins over the Demo key): the witnesses send api.coingecko.com requests to pro-api.coingecko.com with it.
CG_PRO_KEY="${PREDICANT_WITNESS_COINGECKO_PRO_KEY:-}"
unset PREDICANT_WITNESS_KEYS PREDICANT_WITNESS_KEY SWARM_SEED KEEPER_KEYPAIR MM_KEYPAIR SEEDER_KEYPAIR FAUCET_KEYPAIR \
  PREDICANT_BADGE_ATTESTER_KEYPAIR PYTH_API_KEY PREDICANT_WITNESS_COINGECKO_KEY PREDICANT_WITNESS_COINGECKO_PRO_KEY

# A private folder per user, readable by that user only.
home_of() { # home_of <user>: a fresh private folder owned by <user>
  d="$(mktemp -d)"
  chown "$1:$1" "$d"
  chmod 700 "$d"
  echo "$d"
}
write_key() { # write_key <user> <dir> <name> <contents>: a key file only <user> can read
  [ -n "$4" ] || return 0
  ( umask 077 && printf '%s' "$4" > "$2/$3.json" )
  chown "$1:$1" "$2/$3.json"
  echo "$2/$3.json"
}

# as <user> <VAR...> -- <command...>: run as <user> with no privileges, and with only PATH,
# HOME and the named variables (those that are set) in its environment.
as() {
  u=$1
  shift
  vars=""
  while [ "$1" != "--" ]; do vars="$vars $1"; shift; done
  shift
  for v in $vars; do
    eval "isset=\${$v+y}"
    if [ "$isset" = y ]; then eval "val=\$$v"; set -- "$v=$val" "$@"; fi
  done
  exec setpriv --reuid="$u" --regid="$u" --init-groups --no-new-privs --inh-caps=-all --bounding-set=-all \
    env -i PATH="$PATH" HOME="/home/$u" "$@"
}
# Health reports: each part writes its own <name>.json here every minute (RPC calls by
# method, last finished pass, last error, and what it did and what went wrong in `ops`)
# and appends events to <name>.events.jsonl (docs/OPS.md); the gateway reads them for
# /v1/health/detail and its event log. Sticky and world-writable like /tmp: a part can
# add its own file but can't replace or remove another's.
PREDICANT_HEALTH_DIR="${PREDICANT_HEALTH_DIR:-/run/predicant-health}"
mkdir -p "$PREDICANT_HEALTH_DIR"
chmod 1777 "$PREDICANT_HEALTH_DIR"
export PREDICANT_HEALTH_DIR

forever() { # restart a part if it exits
  while true; do ( "$@" ) || true; sleep 5; done
}

# Events: each part may append one JSON object per line to <name>.events.jsonl here; the
# gateway ingests them into its event log (crates/predicant-gateway/src/opsevents.rs). Each
# file belongs to its part and the gateway's group, so the gateway can empty it once read.
events_file() { # events_file <name> <user>
  f="$PREDICANT_HEALTH_DIR/$1.events.jsonl"
  { touch "$f" && chown "$2:gateway" "$f" && chmod 660 "$f"; } 2>/dev/null || true
}
events_file keeper keeper
events_file market-maker mm
events_file witness witness
events_file swarm swarm
events_file seeder seeder
events_file warp witness

# Logs: every part's output goes through `predicant-gateway logpipe <name>`, which passes it on
# to the container's output (Fly's log) as before and keeps a copy here, without wireproxy's
# WireGuard chatter; the gateway stores it in MongoDB for 30 days (src/logs.rs). Only the
# gateway's user can read the folder.
PREDICANT_LOG_DIR="${PREDICANT_LOG_DIR:-/run/predicant-logs}"
mkdir -p "$PREDICANT_LOG_DIR"
chown gateway:gateway "$PREDICANT_LOG_DIR" 2>/dev/null || true
chmod 700 "$PREDICANT_LOG_DIR"
export PREDICANT_LOG_DIR
logpipe() { # <part> 2>&1 | logpipe <name>
  as gateway PREDICANT_LOG_DIR -- predicant-gateway logpipe "$1"
}

# The gateway answers the bots' RPC reads from its own memory on localhost and passes the
# rest on to PREDICANT_RPC, counting each part's calls (crates/predicant-gateway/src/
# local_rpc.rs). bot_rpc <name> prints a part's RPC address; with PREDICANT_LOCAL_RPC=off the
# bots use PREDICANT_RPC directly. Their fallback stays PREDICANT_RPC_FALLBACK, for when the
# gateway is restarting.
LOCAL_RPC="${PREDICANT_LOCAL_RPC:-127.0.0.1:8898}"
export PREDICANT_LOCAL_RPC="$LOCAL_RPC"
bot_rpc() {
  if [ "$LOCAL_RPC" = off ] || [ -z "$LOCAL_RPC" ]; then echo "$PREDICANT_RPC"; else echo "http://$LOCAL_RPC/rpc/$1"; fi
}

# Price-market seeder (`predicant seed-prices --loop`): keeps SOL/USD and BTC/USD price markets
# open near the live price (docs/ARCHITECTURE.md). Off unless PREDICANT_SEEDER=1. Its key is
# SEEDER_KEYPAIR, else a copy of the keeper's: the keeper always works its own markets (readings,
# settlement) and holds the SOL and pUSDC they need. Its own user and folder, like every part.
# Its address is worked out here, before the other parts start, so the market maker quotes its
# markets, the keeper sponsors them and /v1/stats counts them as ours.
SEEDER_ADDR=
if [ "${PREDICANT_SEEDER:-0}" = "1" ]; then
  [ -n "$SEEDER_JSON" ] || SEEDER_JSON="$KEEPER_JSON"
  if [ -n "$SEEDER_JSON" ]; then
    ED="$(home_of seeder)"
    SEEDER="$(write_key seeder "$ED" seeder "$SEEDER_JSON")"
    SEEDER_ADDR=$( ( as seeder -- predicant --keypair "$SEEDER" wallet address ) ) || SEEDER_ADDR=
  fi
  if [ -n "$SEEDER_ADDR" ]; then
    PREDICANT_MM_CREATORS="${PREDICANT_MM_CREATORS:+$PREDICANT_MM_CREATORS,}$SEEDER_ADDR"
    PREDICANT_KEEPER_SPONSORS="${PREDICANT_KEEPER_SPONSORS:+$PREDICANT_KEEPER_SPONSORS,}$SEEDER_ADDR"
  else
    echo "seeder: no key (SEEDER_KEYPAIR or KEEPER_KEYPAIR) or an unreadable one; not starting it" >&2
  fi
fi
SEEDER_JSON=

# Market maker: its own user and key. PREDICANT_MM_CREATORS (optional) names the market
# creators it quotes for.
if [ -n "$MM_JSON" ] && [ "${RUN_MM:-1}" = "1" ]; then
  MD="$(home_of mm)"
  MM="$(write_key mm "$MD" mm "$MM_JSON")"
  ( PREDICANT_RPC="$(bot_rpc mm)"
    forever as mm PREDICANT_RPC PREDICANT_RPC_FALLBACK PREDICANT_GATEWAY PREDICANT_COLLATERAL PREDICANT_MM_CREATORS PREDICANT_HEALTH_DIR -- \
      predicant --keypair "$MM" mm --interval-ms "${MM_INTERVAL_MS:-30000}" ) 2>&1 | logpipe market-maker &
fi
MM_JSON=

# The gateway's own folder: the faucet and badge attester keys and the known-keys list.
GD="$(home_of gateway)"
FAUCET="$(write_key gateway "$GD" faucet "$FAUCET_JSON")"
FAUCET_JSON=
if [ -n "$FAUCET" ]; then export PREDICANT_FAUCET_KEYPAIR="$FAUCET"; fi
# The badge attester key (it signs badge vouchers): the gateway's only.
ATTESTER="$(write_key gateway "$GD" badge-attester "$ATTESTER_JSON")"
ATTESTER_JSON=
if [ -n "$ATTESTER" ]; then export PREDICANT_BADGE_ATTESTER_KEYPAIR="$ATTESTER"; fi

# Witnesses (devnet: several keys in one process; production would run separate witnesses
# on separate servers and operators). Listens on localhost only; the gateway forwards
# /witness/N/* to it.
if [ -n "$WK" ]; then
  WD="$(home_of witness)"
  if [ "${WARP_ENABLE:-0}" = "1" ]; then
    # The WARP route, the fallback when a direct fetch is blocked: a WARP device for this machine
    # behind a SOCKS5 proxy on 127.0.0.1:40000. The supervisor (scripts/warp-supervisor.sh)
    # registers the device (its keys stay in the witness user's folder), runs wireproxy and keeps
    # it working: every minute it checks that traffic passes through the tunnel, tries
    # Cloudflare's other endpoints when nothing has for 3 minutes, and registers a new device when
    # none works, backing off between registrations. It reports in the wireproxy log, warp.json
    # (/v1/health/detail) and the event log.
    WARP_DIR="$WD/warp"
    forever as witness PREDICANT_HEALTH_DIR WARP_ENDPOINTS WARP_CHECK_SECS WARP_TRY_SECS WARP_FAIL_SECS WARP_BACKOFF WARP_PROBE_TARGET -- \
      bash "${WARP_SUPERVISOR:-/app/warp-supervisor.sh}" "$WARP_DIR" 2>&1 | logpipe wireproxy &
    PREDICANT_WITNESS_FALLBACK_PROXY=socks5://127.0.0.1:40000
    # The gateway fetches market context (team names, records) through it too, from sources
    # that refuse this machine's address (ESPN). Exported: only the gateway keeps the environment.
    export PREDICANT_CONTEXT_PROXY="${PREDICANT_CONTEXT_PROXY:-$PREDICANT_WITNESS_FALLBACK_PROXY}"
  fi
  # Plain (unexported) shell variables: `as` hands them to the witness only.
  PREDICANT_WITNESS_KEYS="$WK"
  PREDICANT_WITNESS_BIND=127.0.0.1:8790
  PREDICANT_WITNESS_STATE_DIR="$WD"
  PREDICANT_WITNESS_COINGECKO_KEY="$CG_KEY"
  PREDICANT_WITNESS_COINGECKO_PRO_KEY="$CG_PRO_KEY"
  forever as witness PREDICANT_WITNESS_KEYS PREDICANT_WITNESS_BIND PREDICANT_WITNESS_STATE_DIR PREDICANT_WITNESS_NAME \
    PREDICANT_WITNESS_FALLBACK_PROXY PREDICANT_WITNESS_COINGECKO_KEY PREDICANT_WITNESS_COINGECKO_PRO_KEY PREDICANT_WITNESS_HOST_GAPS PREDICANT_HEALTH_DIR -- predicant-witness 2>&1 | logpipe witness &
  # The keeper asks these witnesses here directly. The witness counts that as this
  # machine's own traffic and keeps slots for it, so strangers filling the public share
  # can't hold up settlement. Only the keeper gets this.
  PREDICANT_WITNESS_URLS=$( ( as witness PREDICANT_WITNESS_KEYS -- predicant-witness --address ) \
    | awk '{printf "%s%s=http://127.0.0.1:8790%s", (NR > 1 ? "," : ""), $1, $2}' ) || PREDICANT_WITNESS_URLS=
  unset PREDICANT_WITNESS_KEYS
  export PREDICANT_WITNESS_UPSTREAM=http://127.0.0.1:8790
fi
WK=

# Keeper: its own user and key, started after the witnesses so it knows where they are.
# PREDICANT_KEEPER_SPONSORS (optional) names the creators whose markets it pays rent for.
if [ -n "$KEEPER_JSON" ]; then
  KD="$(home_of keeper)"
  KEEPER="$(write_key keeper "$KD" keeper "$KEEPER_JSON")"
  # The keeper watches this gateway's account fingerprint to know when to work
  # (no RPC calls); it starts before the gateway and works on a timer until then.
  KEEPER_GW="${PREDICANT_BIND:-127.0.0.1:4881}"
  PREDICANT_GATEWAY="${PREDICANT_GATEWAY:-http://127.0.0.1:${KEEPER_GW##*:}}"
  # PYTH_API_KEY (optional) lets it take readings from Pyth's Hermes when the live feed
  # account has moved past them; PREDICANT_HERMES_URL (optional) points at another Hermes.
  ( PREDICANT_RPC="$(bot_rpc keeper)"
    if [ -n "$PYTH_KEY" ]; then PYTH_API_KEY="$PYTH_KEY"; fi
    # The live end-to-end tests' wallets create short test markets: the keeper works them
    # (delivers, posts readings, settles) so they don't sit unsettled.
    E2E_SPONSORS="${PREDICANT_E2E_KNOWN_KEYS_FILE:-/app/e2e-known-keys.txt}"
    if [ -f "$E2E_SPONSORS" ] && [ "${PREDICANT_E2E_KNOWN_KEYS:-1}" != "0" ]; then PREDICANT_KEEPER_SPONSORS_FILE="$E2E_SPONSORS"; fi
    forever as keeper PREDICANT_RPC PREDICANT_RPC_FALLBACK PREDICANT_GATEWAY PREDICANT_COLLATERAL PREDICANT_WITNESS_URLS PREDICANT_KEEPER_SPONSORS PREDICANT_KEEPER_SPONSORS_FILE PREDICANT_HEALTH_DIR PYTH_API_KEY PREDICANT_HERMES_URL -- \
      predicant --keypair "$KEEPER" keeper --interval-ms "${KEEPER_INTERVAL_MS:-3000}" ) 2>&1 | logpipe keeper &
fi
KEEPER_JSON=
PYTH_KEY=

# The seeder, after the witnesses so it asks them here directly (PREDICANT_WITNESS_URLS), which
# also makes them the witnesses its markets list unless PREDICANT_SEEDER_WITNESSES says otherwise.
if [ -n "$SEEDER_ADDR" ]; then
  ( PREDICANT_RPC="$(bot_rpc seeder)"
    forever as seeder PREDICANT_RPC PREDICANT_RPC_FALLBACK PREDICANT_COLLATERAL PREDICANT_WITNESS_URLS PREDICANT_HEALTH_DIR \
      PREDICANT_SEEDER_INTERVAL_SECS PREDICANT_SEEDER_FEEDS PREDICANT_SEEDER_LEVELS PREDICANT_SEEDER_HORIZONS PREDICANT_SEEDER_STOP_BEFORE \
      PREDICANT_SEEDER_MAX_PER_DAY PREDICANT_SEEDER_MIN_SOL PREDICANT_SEEDER_COLLATERAL_RESERVE PREDICANT_SEEDER_LIQUIDITY PREDICANT_SEEDER_WITNESSES -- \
      predicant --keypair "$SEEDER" seed-prices --loop ) 2>&1 | logpipe seeder &
fi

# The gateway tells the witness each client's address. Behind Fly's proxy that is the
# Fly-Client-IP header; set PREDICANT_CLIENT_IP_HEADER to another header, or to empty to
# use the connection's address, when hosted elsewhere.
export PREDICANT_CLIENT_IP_HEADER="${PREDICANT_CLIENT_IP_HEADER-fly-client-ip}"

# The live end-to-end tests' wallets (web/e2e-live/known-keys.txt: public keys only, copied into
# the image) count as "ours" in /v1/stats, beside the keys PREDICANT_KNOWN_KEYS_FILE names.
# PREDICANT_E2E_KNOWN_KEYS=0 leaves them out.
E2E_KNOWN="${PREDICANT_E2E_KNOWN_KEYS_FILE:-/app/e2e-known-keys.txt}"
if [ -f "$E2E_KNOWN" ] && [ "${PREDICANT_E2E_KNOWN_KEYS:-1}" != "0" ]; then
  BASE_KNOWN="$GD/known-base.txt"
  : > "$BASE_KNOWN"
  if [ -n "${PREDICANT_KNOWN_KEYS_FILE:-}" ] && [ -f "$PREDICANT_KNOWN_KEYS_FILE" ]; then cat "$PREDICANT_KNOWN_KEYS_FILE" >> "$BASE_KNOWN"; echo >> "$BASE_KNOWN"; fi
  cat "$E2E_KNOWN" >> "$BASE_KNOWN"
  chown gateway:gateway "$BASE_KNOWN"
  export PREDICANT_KNOWN_KEYS_FILE="$BASE_KNOWN"
  # The markets these wallets create are test markets: the Health page shows their late
  # deadlines (a short price market devnet's Pyth feed skipped) as notes, not problems.
  export PREDICANT_TEST_KEYS_FILE="${PREDICANT_TEST_KEYS_FILE:-$E2E_KNOWN}"
fi

# Devnet test apparatus: thirty-four procedural agents trading through the gateway's MCP tools
# and Swig mandates (web/tools/agent/swarm). Only when SWARM_SEED is set and SWARM_ENABLE
# isn't 0; the swarm itself refuses anything but devnet. Its addresses are added to the
# known keys so /v1/stats counts it as "ours".
if [ -n "$SW" ] && [ "${SWARM_ENABLE:-1}" != "0" ]; then
  SD="$(home_of swarm)"
  if ( SWARM_SEED="$SW"; as swarm SWARM_SEED -- node --no-deprecation /app/swarm.cjs addresses ) > "$GD/swarm-keys.txt"; then
    KNOWN="$GD/known-keys.txt"
    : > "$KNOWN"
    if [ -n "${PREDICANT_KNOWN_KEYS_FILE:-}" ] && [ -f "$PREDICANT_KNOWN_KEYS_FILE" ]; then cat "$PREDICANT_KNOWN_KEYS_FILE" >> "$KNOWN"; echo >> "$KNOWN"; fi
    cat "$GD/swarm-keys.txt" >> "$KNOWN"
    chown gateway:gateway "$KNOWN" "$GD/swarm-keys.txt"
    export PREDICANT_KNOWN_KEYS_FILE="$KNOWN"
    GW_PORT="${PREDICANT_BIND:-127.0.0.1:4881}"
    GW_PORT="${GW_PORT##*:}"
    SWARM_SEED="$SW"
    SWARM_GATEWAY_URL="${SWARM_GATEWAY_URL:-http://127.0.0.1:$GW_PORT}"
    SWARM_STATE_FILE="${SWARM_STATE_FILE:-$SD/swarm-state.json}"
    # Reads and sends through the gateway's localhost endpoint; its WebSocket (for
    # confirmations) stays on PREDICANT_RPC, which the swarm derives SWARM_WS_URL from.
    SWARM_RPC_URL="${SWARM_RPC_URL:-$(bot_rpc swarm)}"
    forever as swarm SWARM_SEED SWARM_GATEWAY_URL SWARM_STATE_FILE SWARM_RPC_URL SWARM_WS_URL SWARM_ENABLE PREDICANT_RPC PREDICANT_HEALTH_DIR -- \
      node --no-deprecation /app/swarm.cjs run 2>&1 | logpipe swarm &
    unset SWARM_SEED
  else
    echo "swarm: could not derive its addresses (check SWARM_SEED); not starting it" >&2
  fi
fi
SW=

# The seeder's address counts as "ours" in /v1/stats too.
if [ -n "$SEEDER_ADDR" ]; then
  SK="$GD/known-seeder.txt"
  : > "$SK"
  if [ -n "${PREDICANT_KNOWN_KEYS_FILE:-}" ] && [ -f "$PREDICANT_KNOWN_KEYS_FILE" ]; then cat "$PREDICANT_KNOWN_KEYS_FILE" >> "$SK"; echo >> "$SK"; fi
  echo "$SEEDER_ADDR  # price-market seeder" >> "$SK"
  chown gateway:gateway "$SK"
  export PREDICANT_KNOWN_KEYS_FILE="$SK"
fi

# The gateway keeps the rest of the environment (its own settings and secrets), as its own
# user. HOME points at its folder. It keeps its own log lines as it writes them.
HOME="$GD"
export HOME
exec setpriv --reuid=gateway --regid=gateway --init-groups --no-new-privs --inh-caps=-all --bounding-set=-all predicant-gateway serve
