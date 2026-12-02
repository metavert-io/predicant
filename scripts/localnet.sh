#!/usr/bin/env bash
# Run Predicant end to end on a local validator (localhost only):
#   scripts/localnet.sh start   validator with the program, test USDC, funded keys and a SOL/USD Pyth account
#   scripts/localnet.sh stop
# Keys live in ~/.config/predicant/localnet (never in the repo).
# WARNING: solana-test-validator has no option to keep its RPC (8899/8900) and faucet (9900)
# ports on localhost. Run this only on a machine whose network you trust.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STATE="${PREDICANT_LOCAL_STATE:-$HOME/.config/predicant/localnet}"
LEDGER="$STATE/ledger"
RPC="http://127.0.0.1:8899"
PROGRAM_ID="97v2yB83FQMAVept7n84HuchcdbRLxv9vJ9JNACwWJLT"
PYTH_ACCOUNT="7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE"   # SOL/USD sponsored feed address
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
CLI="$ROOT/target/debug/predicant"

pyth_dump() {
  # A verified-looking PriceUpdateV2 owned by the Pyth receiver, published $2 seconds from now at price $1 (USD).
  python3 - "$1" "$2" "$3" <<'PY'
import base64, json, struct, sys, time
out, price, ahead = sys.argv[1], float(sys.argv[2]), int(sys.argv[3])
disc = bytes([34,241,35,99,157,126,244,205])
feed = bytes.fromhex("ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d")
p = int(round(price * 1e8)); t = int(time.time()) + ahead
data = disc + bytes(32) + bytes([1]) + feed + struct.pack("<qQiqqqQQ", p, 10_000_000, -8, t, t-1, p, 10_000_000, 1)
json.dump({"pubkey": "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE", "account": {"lamports": 2_000_000, "data": [base64.b64encode(data).decode(), "base64"], "owner": "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ", "executable": False, "rentEpoch": 0, "space": len(data)}}, open(out, "w"))
print(t)
PY
}

case "${1:-start}" in
  start)
    mkdir -p "$STATE" && chmod 700 "$STATE"
    for k in creator keeper mm alice bob; do
      [ -f "$STATE/$k.json" ] || solana-keygen new --no-bip39-passphrase -s -o "$STATE/$k.json" >/dev/null
    done
    PRICE="${PYTH_PRICE:-80.50}"; AHEAD="${PYTH_AHEAD:-150}"
    PUBLISH=$(pyth_dump "$STATE/pyth.json" "$PRICE" "$AHEAD")
    rm -rf "$LEDGER"
    solana-test-validator --ledger "$LEDGER" --bind-address 127.0.0.1 --rpc-port 8899 --faucet-port 9900 --quiet --reset \
      --bpf-program "$PROGRAM_ID" "$ROOT/target/deploy/predicant.so" \
      --account "$PYTH_ACCOUNT" "$STATE/pyth.json" > "$STATE/validator.log" 2>&1 &
    echo $! > "$STATE/validator.pid"
    for _ in $(seq 1 60); do solana -u "$RPC" cluster-version >/dev/null 2>&1 && break; sleep 0.5; done
    for k in creator keeper mm alice bob; do solana -u "$RPC" airdrop 100 "$(solana-keygen pubkey "$STATE/$k.json")" >/dev/null; done
    MINT=$("$CLI" --rpc "$RPC" --keypair "$STATE/creator.json" --json faucet init | python3 -c 'import sys,json;print(json.load(sys.stdin)["mint"])')
    echo "$MINT" > "$STATE/usdc-mint"
    for k in creator keeper mm alice bob; do
      "$CLI" --rpc "$RPC" --keypair "$STATE/creator.json" --collateral "$MINT" faucet mint "$(solana-keygen pubkey "$STATE/$k.json")" --amount 10000 >/dev/null
    done
    echo "Local validator on $RPC (pid $(cat "$STATE/validator.pid"))"
    echo "Test USDC mint: $MINT"
    echo "SOL/USD Pyth reading: $PRICE published at $PUBLISH (now + ${AHEAD}s)"
    echo "Keys: $STATE/{creator,keeper,mm,alice,bob}.json"
    ;;
  stop)
    [ -f "$STATE/validator.pid" ] && kill "$(cat "$STATE/validator.pid")" 2>/dev/null || true
    rm -f "$STATE/validator.pid"; echo stopped ;;
  *) echo "usage: $0 start|stop"; exit 1 ;;
esac
