#!/bin/sh
# Start the keeper and market-maker bots (when their keys are provided) and the gateway.
# Keys arrive as JSON keypair contents in environment variables and are written
# to a private folder that only this process can read.
set -eu
KEYS="$(mktemp -d)"
chmod 700 "$KEYS"
write_key() { # name var
  eval "val=\${$2:-}"
  if [ -n "$val" ]; then printf '%s' "$val" > "$KEYS/$1.json"; chmod 600 "$KEYS/$1.json"; echo "$KEYS/$1.json"; fi
}
KEEPER=$(write_key keeper KEEPER_KEYPAIR || true)
MM=$(write_key mm MM_KEYPAIR || true)
FAUCET=$(write_key faucet FAUCET_KEYPAIR || true)
unset KEEPER_KEYPAIR MM_KEYPAIR FAUCET_KEYPAIR

forever() { # restart a bot if it exits
  while true; do "$@" || true; sleep 5; done
}
if [ -n "$KEEPER" ]; then forever predicant --keypair "$KEEPER" keeper --interval-ms "${KEEPER_INTERVAL_MS:-1500}" & fi
if [ -n "$MM" ] && [ "${RUN_MM:-1}" = "1" ]; then forever predicant --keypair "$MM" mm --interval-ms "${MM_INTERVAL_MS:-6000}" & fi
if [ -n "$FAUCET" ]; then export PREDICANT_FAUCET_KEYPAIR="$FAUCET"; fi
exec predicant-gateway serve
