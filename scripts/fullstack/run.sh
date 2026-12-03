#!/usr/bin/env bash
# Predicant end to end on Surfpool: the programs, the CLI, a witness service, the keeper bot
# and the gateway, all on this machine, then a check of what the gateway reports.
#
#   scripts/fullstack/run.sh
#
# Needs: surfpool 1.9 or later, the Solana CLI (solana, solana-keygen), python3, curl, and built
#   - programs: $SO_DIR/predicant.so and predicant_badges.so (anchor build)
#   - binaries: $BIN_DIR/predicant, predicant-gateway, predicant-witness
#     (cargo build -p predicant-cli -p predicant-gateway -p predicant-witness)
# SO_DIR and BIN_DIR default to $CARGO_TARGET_DIR (else ./target) /deploy and /debug.
#
# What happens:
#   1. Surfpool starts offline (no datasource, 127.0.0.1 only) with 40 ms slots, so a
#      600-slot challenge window passes in about 25 seconds; its clock follows the wall clock.
#   2. Both programs are written at their real addresses (surfnet_writeProgram).
#   3. Wallets get SOL; a test dollar mint is created and funded (`predicant faucet`).
#   4. Four witness keys are registered on chain and served by one local predicant-witness.
#   5. A SOL/USD price market (YES at or above the price) and a web-proof market (YES when a
#      fixture JSON says so) are created; the gateway and a keeper start.
#   6. Two wallets trade both markets; the keeper clears the batches.
#   7. After close, three Pyth readings are written at the times the program asks for and the
#      keeper posts them; it asks the witnesses for the web result and posts that; both
#      markets settle YES; both wallets redeem.
#   8. The gateway's /v1 answers are checked against all of that. Everything is torn down.
#
# Pyth: an offline Surfpool can't reach the real feed, so the SOL/USD sponsored feed account is
# written directly (a fully verified PriceUpdateV2, scripts/fullstack/surfnet.py). The price
# market's witnesses still fetch the live SOL price and volume (CoinGecko or GeckoTerminal), and
# the web market's witnesses fetch the fixture from raw.githubusercontent.com at a fixed commit:
# a witness only fetches public https URLs. No transaction goes to any public cluster.
#
# FULLSTACK_KEEP=1 keeps the state folder (keys, logs) for a look afterwards;
# FULLSTACK_PAUSE_ON_FAIL=<seconds> keeps everything running that long after a failure.
set -euo pipefail

ROOT="${FULLSTACK_ROOT:-$(cd "$(dirname "$0")/../.." && pwd)}"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
SO_DIR="${SO_DIR:-$TARGET/deploy}"
BIN_DIR="${BIN_DIR:-$TARGET/debug}"
RPC_PORT="${FULLSTACK_RPC_PORT:-18899}"
GW_PORT="${FULLSTACK_GATEWAY_PORT:-14881}"
WIT_PORT="${FULLSTACK_WITNESS_PORT:-18790}"
SLOT_MS="${FULLSTACK_SLOT_MS:-40}"
RPC="http://127.0.0.1:$RPC_PORT"
GW="http://127.0.0.1:$GW_PORT"
PROGRAM_ID="9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy"
BADGES_ID="Cq5reR36nhGtJf1NX2DiUQhszozDLDNsmeoMerP9mdAq"
FIXTURE_PATH="scripts/fullstack/web-result.json"
FIXTURE_REF="${FULLSTACK_FIXTURE_REF:-$(git -C "$ROOT" log -1 --format=%H -- "$FIXTURE_PATH")}"
FIXTURE_URL="https://raw.githubusercontent.com/metavert-io/predicant/$FIXTURE_REF/$FIXTURE_PATH"
SURF="python3 -I $ROOT/scripts/fullstack/surfnet.py $RPC"
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"

# The EXIT trap may fire inside a redirected command; keep the terminal at hand for its report.
exec 3>&1 4>&2
STATE="$(mktemp -d "${TMPDIR:-/tmp}/predicant-fullstack.XXXXXX")"
chmod 700 "$STATE"
PIDS=()
START=$(date +%s)

log() { echo "[$(( $(date +%s) - START ))s] $*"; }
cleanup() {
  local code=$?
  exec 1>&3 2>&4
  if [ "$code" != 0 ] && [ -n "${FULLSTACK_PAUSE_ON_FAIL:-}" ]; then
    echo "failed; the stack stays up for ${FULLSTACK_PAUSE_ON_FAIL}s or until Ctrl-C (RPC $RPC, gateway $GW, state $STATE)"
    trap 'echo "tearing down"' INT TERM
    sleep "$FULLSTACK_PAUSE_ON_FAIL" & wait $! || true
  fi
  for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill -INT "$p" 2>/dev/null || true; done
  sleep 2
  # Surfpool ignores SIGTERM; whatever is left gets SIGKILL.
  for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill -9 "$p" 2>/dev/null || true; done
  if [ "$code" != 0 ]; then
    for f in surfpool gateway keeper witness; do
      [ -f "$STATE/$f.log" ] && { echo "--- last lines of $f.log"; tail -n 25 "$STATE/$f.log"; }
    done
  fi
  if [ "${FULLSTACK_KEEP:-0}" = 1 ]; then echo "state kept in $STATE"; else rm -rf "$STATE"; fi
  log "done (exit $code)"
}
trap cleanup EXIT
# A signal ends the run through the EXIT trap, so everything started is still stopped.
trap 'exit 130' INT TERM
fail() { echo "FAIL: $*" >&2; exit 1; }
need() { command -v "$1" >/dev/null || fail "$1 not found"; }
for t in surfpool solana solana-keygen python3 curl; do need "$t"; done
# The program is built for sBPF v3, which Surfpool runs from 1.9 (solana-core 4.x); older
# versions put a placeholder program at the address and every instruction "succeeds".
SURF_VERSION=$(surfpool --version | awk '{print $2}')
python3 -I -c 'import sys; v=tuple(int(x) for x in sys.argv[1].split(".")[:2]); sys.exit(0 if v >= (1, 9) else 1)' "$SURF_VERSION" \
  || fail "surfpool $SURF_VERSION is too old (1.9 or later runs sBPF v3 programs)"
for b in predicant predicant-gateway predicant-witness; do [ -x "$BIN_DIR/$b" ] || fail "$BIN_DIR/$b not built"; done
for s in predicant predicant_badges; do [ -f "$SO_DIR/$s.so" ] || fail "$SO_DIR/$s.so not built"; done

# jq-free JSON reads: j FILE 'python expression over d'
j() { python3 -I -c "import json,sys; d=json.load(open(sys.argv[1])); print($2)" "$1"; }
cli() { "$BIN_DIR/predicant" --rpc "$RPC" --gateway "$GW" ${MINT:+--collateral "$MINT"} "$@"; }
gw() { curl -sf -m 10 "$GW$1" -o "$STATE/$2" || fail "GET $1"; }
wait_for() { # wait_for SECONDS DESCRIPTION COMMAND...
  local until=$(( $(date +%s) + $1 )) what="$2"; shift 2
  until "$@" >/dev/null 2>&1; do [ "$(date +%s)" -lt "$until" ] || fail "timed out waiting for $what"; sleep 1; done
}

# 1. Surfpool
log "starting Surfpool on $RPC ($SLOT_MS ms slots)"
(cd "$STATE" && exec surfpool start --offline --no-tui --no-studio --no-deploy --ci \
  --host 127.0.0.1 -p "$RPC_PORT" -w $((RPC_PORT + 1)) -s $((RPC_PORT + 2)) --slot-time "$SLOT_MS" \
  > "$STATE/surfpool.log" 2>&1) &
PIDS+=($!)
wait_for 60 "Surfpool" $SURF now

# 2. Programs at their real addresses
$SURF program "$PROGRAM_ID" "$SO_DIR/predicant.so"
$SURF program "$BADGES_ID" "$SO_DIR/predicant_badges.so"

# 3. Wallets and the test dollar
for k in creator keeper alice bob operator; do
  solana-keygen new --no-bip39-passphrase -s -o "$STATE/$k.json" >/dev/null
  eval "${k}_pk=$(solana-keygen pubkey "$STATE/$k.json")"
  solana -u "$RPC" airdrop 100 "$(solana-keygen pubkey "$STATE/$k.json")" >/dev/null
done
MINT=""
MINT=$(cli --keypair "$STATE/creator.json" --json faucet init | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["mint"])')
for k in creator keeper alice bob; do
  cli --keypair "$STATE/creator.json" faucet mint "$(solana-keygen pubkey "$STATE/$k.json")" --amount 10000 >/dev/null
done
log "test dollar mint $MINT; wallets funded"

# 4. Witnesses: four keys, registered on chain, served by one local process
WKEYS=""; WADDRS=""
for i in 0 1 2 3; do
  a=$(cli --json witness keygen "$STATE/witness$i.key" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["address"])')
  cli --keypair "$STATE/operator.json" witness register --key-file "$STATE/witness$i.key" --name "fullstack $i" \
    --endpoint "https://witness$i.fullstack.invalid" --stake 0.5 >/dev/null
  WKEYS="$WKEYS${WKEYS:+,}$(cat "$STATE/witness$i.key")"
  WADDRS="$WADDRS${WADDRS:+,}$a"
done
mkdir -p "$STATE/witness-state"
PREDICANT_WITNESS_KEYS="$WKEYS" PREDICANT_WITNESS_STATE_DIR="$STATE/witness-state" \
  "$BIN_DIR/predicant-witness" --bind "127.0.0.1:$WIT_PORT" --name "fullstack" > "$STATE/witness.log" 2>&1 &
PIDS+=($!)
unset WKEYS
wait_for 30 "the witness service" curl -sf "http://127.0.0.1:$WIT_PORT/health"
# Each registered address is asked at this process's own route for it (its "path", /w/1 …).
curl -sf "http://127.0.0.1:$WIT_PORT/identity" -o "$STATE/identity.json"
PREDICANT_WITNESS_URLS=$(python3 -I - "$STATE/identity.json" "$WIT_PORT" <<'PY'
import json, sys
d = json.load(open(sys.argv[1])); port = sys.argv[2]
ws = d.get("witnesses", d) if isinstance(d, dict) else d
print(",".join(f"{w['address']}=http://127.0.0.1:{port}{w['path']}" for w in ws))
PY
)
export PREDICANT_WITNESS_URLS
log "4 witnesses registered: $WADDRS"

# 5. Markets. The price market opens on a Pyth reading at the live price its witnesses see.
PRICE=$(python3 -I - <<'PY'
import json, urllib.request
SOL = "So11111111111111111111111111111111111111112"
for url, pick in [
    (f"https://api.coingecko.com/api/v3/simple/token_price/solana?contract_addresses={SOL}&vs_currencies=usd", lambda d: d[SOL]["usd"]),
    (f"https://api.geckoterminal.com/api/v2/networks/solana/tokens/{SOL}", lambda d: d["data"]["attributes"]["price_usd"]),
]:
    try:
        req = urllib.request.Request(url, headers={"user-agent": "predicant-fullstack-test"})
        print(f"{float(pick(json.load(urllib.request.urlopen(req, timeout=15)))):.4f}"); break
    except Exception:
        continue
else:
    raise SystemExit("no SOL price from CoinGecko or GeckoTerminal")
PY
)
NOW=$($SURF now)
$SURF pyth "$PRICE" "$NOW" >/dev/null
LEVEL=$(python3 -I -c "import sys; print(f'{float(sys.argv[1]) * 0.99:.2f}')" "$PRICE")
PCLOSE=$(( NOW + 150 ))
cli --keypair "$STATE/creator.json" --json create price --feed SOL/USD --above "$LEVEL" --witness "$WADDRS" \
  --at "$PCLOSE" --challenge-slots 600 > "$STATE/price-market.json"
PRICE_MKT=$(j "$STATE/price-market.json" 'd.get("market") or d.get("address")')
log "price market $PRICE_MKT: SOL/USD at or above $LEVEL at $PCLOSE (opened at $PRICE)"

WCLOSE=$(( $($SURF now) + 120 ))
cli --keypair "$STATE/creator.json" --json create web --url "$FIXTURE_URL" --witnesses "$WADDRS" \
  --mode final-result --guard-pointer /status --guard-equals '"Final"' --pointer /winner --equals '"YES"' \
  --at "$WCLOSE" --challenge-slots 600 --grace-secs 900 > "$STATE/web-market.json"
WEB_MKT=$(j "$STATE/web-market.json" 'd.get("market") or d.get("address")')
log "web market $WEB_MKT: $FIXTURE_URL says winner YES, closes $WCLOSE"

"$BIN_DIR/predicant-gateway" --rpc "$RPC" --cluster localnet --collateral "$MINT" \
  --known-keys "$creator_pk,$keeper_pk,$operator_pk" serve --bind "127.0.0.1:$GW_PORT" > "$STATE/gateway.log" 2>&1 &
PIDS+=($!)
wait_for 60 "the gateway" curl -sf "$GW/v1/health"
"$BIN_DIR/predicant" --rpc "$RPC" --gateway "$GW" --keypair "$STATE/keeper.json" keeper \
  --interval-ms 1000 --idle-ms 2000 --sponsor "$creator_pk" > "$STATE/keeper.log" 2>&1 &
PIDS+=($!)

# 6. Trades: Alice buys YES and Bob buys NO in both markets; the keeper clears them.
for m in "$PRICE_MKT" "$WEB_MKT"; do
  cli --keypair "$STATE/alice.json" buy "$m" yes --budget 20 >/dev/null
  cli --keypair "$STATE/bob.json" buy "$m" no --budget 10 >/dev/null
done
filled() { curl -sf "$GW/v1/trades?limit=50" | python3 -I -c '
import json,sys; d=json.load(sys.stdin); rows=d if isinstance(d,list) else d.get("trades",[])
sys.exit(0 if sum(1 for r in rows if str(r.get("status","")).lower()=="filled") >= 4 else 1)'; }
wait_for 120 "four filled orders in /v1/trades" filled
log "4 orders filled"
gw /v1/totals totals-open.json
[ "$(j "$STATE/totals-open.json" 'd["open_positions"]')" -ge 4 ] || fail "/v1/totals: fewer than 4 open positions"
[ "$(j "$STATE/totals-open.json" 'd["held_in_markets"] > 0')" = True ] || fail "/v1/totals: nothing held in the markets"
log "totals while open: $(j "$STATE/totals-open.json" 'd["open_positions"]') positions, $(j "$STATE/totals-open.json" 'd["held_in_markets"]') held"

# 7. Settlement. The program takes three readings: the first update at or after close, +30 s and +60 s.
for at in "$PCLOSE" $((PCLOSE + 30)) $((PCLOSE + 60)); do
  $SURF wait-time "$at"
  $SURF pyth "$PRICE" "$at" $((at - 1)) >/dev/null
  log "Pyth reading for $at written"
done
settled() { curl -sf "$GW/v1/markets/$1" | python3 -I -c '
import json,sys; d=json.load(sys.stdin); m=d.get("market", d)
sys.exit(0 if str(m.get("status","")).lower()=="settled" else 1)'; }
wait_for 300 "the price market to settle" settled "$PRICE_MKT"
log "price market settled"
wait_for 420 "the web market to settle" settled "$WEB_MKT"
log "web market settled"
for m in "$PRICE_MKT" "$WEB_MKT"; do
  for w in alice bob; do cli --keypair "$STATE/$w.json" redeem "$m" >/dev/null; done
done
log "both wallets redeemed"

# 8. What the gateway says
sleep 3
gw /v1/health health.json
[ "$(j "$STATE/health.json" 'd["ok"]')" = True ] || fail "/v1/health not ok"
gw "/v1/markets/$PRICE_MKT" price.json
gw "/v1/markets/$WEB_MKT" web.json
for f in price web; do
  [ "$(j "$STATE/$f.json" 'str(d.get("market", d).get("outcome")).lower()')" = yes ] || fail "$f market outcome: $(j "$STATE/$f.json" 'd.get("market", d).get("outcome")')"
done
gw /v1/markets markets.json
[ "$(j "$STATE/markets.json" 'len(d["markets"])')" = 2 ] || fail "/v1/markets doesn't list exactly the 2 markets"
gw /v1/totals totals-end.json
[ "$(j "$STATE/totals-end.json" 'd["open_positions"]')" = 0 ] || fail "/v1/totals: positions still open after redeeming"
gw "/v1/history/$alice_pk" history-alice.json
gw "/v1/history/$bob_pk" history-bob.json
[ "$(j "$STATE/history-alice.json" 'd["record"]["won"]')" = 2 ] || fail "Alice's history: $(j "$STATE/history-alice.json" 'd["record"]')"
[ "$(j "$STATE/history-bob.json" 'd["record"]["lost"]')" = 2 ] || fail "Bob's history: $(j "$STATE/history-bob.json" 'd["record"]')"
[ "$(j "$STATE/history-alice.json" 'd["summary"]["pnl"] > 0')" = True ] || fail "Alice's gain isn't positive"
log "gateway checks passed: health, markets (2, both YES), trades, totals, history"
log "PASS in $(( $(date +%s) - START ))s"

# Optional: another command against the running stack (e.g. the k6 load test), with BASE set
# to the gateway. A market that stays open for an hour gives its order builds somewhere to go.
if [ -n "${FULLSTACK_AFTER:-}" ]; then
  cli --keypair "$STATE/creator.json" --json create web --url "$FIXTURE_URL" --witnesses "$WADDRS" \
    --mode final-result --guard-pointer /status --guard-equals '"Final"' --pointer /winner --equals '"YES"' \
    --at "$(( $($SURF now) + 3600 ))" --challenge-slots 600 > "$STATE/load-market.json"
  LOAD_MKT=$(j "$STATE/load-market.json" 'd.get("market") or d.get("address")')
  cli --keypair "$STATE/alice.json" buy "$LOAD_MKT" yes --budget 5 >/dev/null
  trading() { curl -sf "$GW/v1/markets" | python3 -I -c '
import json,sys; ms=json.load(sys.stdin)["markets"]
sys.exit(0 if any(m["address"]==sys.argv[1] and m["status"]=="trading" for m in ms) else 1)' "$LOAD_MKT"; }
  wait_for 60 "the gateway to list the open market" trading
  log "running: $FULLSTACK_AFTER"
  BASE="$GW" bash -c "$FULLSTACK_AFTER" || fail "FULLSTACK_AFTER failed"
fi
