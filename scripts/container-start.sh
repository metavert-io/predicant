#!/bin/sh
# Start the keeper and market-maker bots (when their keys are provided) and the gateway.
# Keys arrive as JSON keypair contents in environment variables and are written
# to a private folder that only this process can read.
set -eu
# Witness signing keys: take them out of the environment before anything else
# starts, so only predicant-witness ever sees them (not the keeper, the
# market maker, wireproxy or the gateway). WK is a plain shell variable, which
# child processes don't inherit.
WK="${PREDICANT_WITNESS_KEYS:-${PREDICANT_WITNESS_KEY:-}}"
unset PREDICANT_WITNESS_KEYS PREDICANT_WITNESS_KEY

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

# Witnesses (devnet: several keys in one process; production would run
# separate witnesses on separate servers and operators). Listens on
# localhost only; the gateway forwards /witness/N/* to it.
if [ -n "$WK" ]; then
  if [ "${WARP_ENABLE:-0}" = "1" ]; then
    # A fresh WARP device for this machine, used as the fallback route when a
    # direct fetch is blocked. Its keys live only in this private folder.
    WARP="$(mktemp -d)"; chmod 700 "$WARP"
    ( cd "$WARP" && wgcf register --accept-tos >/dev/null 2>&1 && wgcf generate >/dev/null 2>&1 \
      && printf 'WGConfig = %s/wgcf-profile.conf\n\n[Socks5]\nBindAddress = 127.0.0.1:40000\n' "$WARP" > wireproxy.conf ) \
      && { forever wireproxy -c "$WARP/wireproxy.conf" & export PREDICANT_WITNESS_FALLBACK_PROXY=socks5://127.0.0.1:40000; } \
      || echo "WARP setup failed; witnesses fetch directly only" >&2
  fi
  # Only this subshell exports the keys, and only predicant-witness runs in it.
  (
    unset PREDICANT_FAUCET_KEYPAIR
    PREDICANT_WITNESS_KEYS="$WK"
    PREDICANT_WITNESS_BIND=127.0.0.1:8790
    export PREDICANT_WITNESS_KEYS PREDICANT_WITNESS_BIND
    forever predicant-witness
  ) &
  export PREDICANT_WITNESS_UPSTREAM=http://127.0.0.1:8790
fi
WK=
exec predicant-gateway serve
