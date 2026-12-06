#!/bin/sh
# Post-deploy canary: read-only checks against a running gateway and web app.
#   scripts/canary.sh [BASE_URL] [EXPECTED_COMMIT]
#   BASE_URL defaults to https://predicant.metavert.io; EXPECTED_COMMIT to none (not checked).
# Exits non-zero on the first failed check and prints how to roll back. It never rolls back itself.
# A handful of GET requests: cached reads, except /v1/markets/{address}, which makes one RPC call.
#
# Then, on devnet only and when this machine can run them, the live end-to-end tests
# (web/e2e-live: a real browser, a test wallet, real transactions; about five minutes and a
# few thousandths of devnet SOL). They run when the e2e treasury key is present
# (PREDICANT_E2E_TREASURY, default ~/.config/predicant/devnet/e2e-treasury.json) and
# web/node_modules is installed; CANARY_E2E=0 skips them. They don't wait for the run's
# market to settle (CANARY_E2E_SETTLE_MIN, default 0).
set -eu
BASE="${1:-https://predicant.metavert.io}"
BASE="${BASE%/}"
EXPECT="${2:-}"
APP="${FLY_APP:-predicant}"
# After a restart the indexer catches up first; wait up to this long for it.
WAIT_SECS="${CANARY_WAIT_SECS:-240}"
MAX_LAG="${CANARY_MAX_LAG_SLOTS:-150}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fail() {
  echo "canary: FAIL: $1" >&2
  case "$BASE" in
    *predicant.metavert.io*)
      echo "canary: to roll back, find the previous image with  fly releases -a $APP --image" >&2
      echo "canary: and redeploy it with  fly deploy -a $APP --image <registry.fly.io/$APP:deployment-...> --ha=false" >&2 ;;
  esac
  exit 1
}
ok() { echo "canary: ok   $1"; }
get() { curl -sS -m 20 -o "$TMP/$2" -w '%{http_code} %{content_type}' "$BASE$1" 2>"$TMP/err" || echo "000 -"; }
json() { python3 -I -c "import json,sys; d=json.load(open(sys.argv[1])); print($2)" "$TMP/$1"; }

# 1. Health: answers ok, indexer caught up, and the commit served is the one deployed.
deadline=$(( $(date +%s) + WAIT_SECS ))
while :; do
  set -- $(get /v1/health health.json)
  if [ "$1" = 200 ] && [ "$(json health.json 'd.get("ok") is True')" = True ]; then
    lag=$(json health.json 'max(0, (d.get("rpc_slot") or 0) - (d.get("indexed_slot") or 0))')
    [ "$lag" -le "$MAX_LAG" ] && break
    why="indexer $lag slots behind"
  else
    why="health answered $1"
  fi
  [ "$(date +%s)" -ge "$deadline" ] && fail "/v1/health not ready after ${WAIT_SECS}s ($why)"
  sleep 5
done
ok "/v1/health: ok, indexer $lag slots behind, $(json health.json 'd.get("markets")') markets"
served=$(json health.json 'd.get("commit") or ""')
if [ -n "$EXPECT" ]; then
  if [ -z "$served" ]; then
    echo "canary: warn /v1/health has no commit field (a build from before it was added); not checked"
  else
    # Either may be abbreviated: one must be a prefix of the other.
    case "$EXPECT" in "$served"*) match=1 ;; *) case "$served" in "$EXPECT"*) match=1 ;; *) match=0 ;; esac ;; esac
    [ "$match" = 1 ] || fail "serving commit $served, expected $EXPECT"
    ok "serving commit $served"
  fi
fi

# 2. Totals: money is counted wherever positions are open (the vault lookup of #36).
set -- $(get /v1/totals totals.json)
[ "$1" = 200 ] || fail "/v1/totals answered $1"
pos=$(json totals.json 'd.get("open_positions", 0)')
held=$(json totals.json 'd.get("held_in_markets", 0)')
if [ "$pos" -gt 0 ] && [ "$held" -le 0 ]; then fail "/v1/totals: $pos open positions but held_in_markets is $held"; fi
ok "/v1/totals: $pos open positions, $held base units held"

# 3. Markets: the list answers and one market's own route does too.
set -- $(get /v1/markets markets.json)
[ "$1" = 200 ] || fail "/v1/markets answered $1"
n=$(json markets.json 'len(d if isinstance(d, list) else d.get("markets", []))')
first=$(json markets.json '((d if isinstance(d, list) else d.get("markets", [])) or [{}])[0].get("address") or ""')
[ "$n" -gt 0 ] || fail "/v1/markets is empty"
set -- $(get "/v1/markets/$first" market.json)
[ "$1" = 200 ] || fail "/v1/markets/$first answered $1"
ok "/v1/markets: $n markets; /v1/markets/{address} answers"

# 4. The web app: the page loads and so does the script bundle it names.
set -- $(get / index.html)
[ "$1" = 200 ] || fail "/ answered $1"
bundle=$(grep -o '/assets/index-[A-Za-z0-9_-]*\.js' "$TMP/index.html" | head -1 || true)
[ -n "$bundle" ] || fail "/ names no /assets/index-*.js bundle"
set -- $(get "$bundle" bundle.js)
[ "$1" = 200 ] || fail "$bundle answered $1"
case "$2" in *javascript*) ;; *) fail "$bundle served as $2" ;; esac
size=$(wc -c < "$TMP/bundle.js" | tr -d ' ')
[ "$size" -gt 50000 ] || fail "$bundle is only $size bytes"
ok "web app: / and $bundle ($size bytes)"
echo "canary: all read-only checks passed for $BASE"

# 5. Live end-to-end tests (guarded; see the header).
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TREASURY="${PREDICANT_E2E_TREASURY:-$HOME/.config/predicant/devnet/e2e-treasury.json}"
cluster=$(json health.json 'd.get("cluster") or ""')
if [ "${CANARY_E2E:-1}" = 0 ]; then
  echo "canary: skip live e2e (CANARY_E2E=0)"
elif [ "$cluster" != devnet ]; then
  echo "canary: skip live e2e ($BASE is on ${cluster:-an unknown cluster}, not devnet)"
elif [ ! -f "$TREASURY" ] || [ ! -d "$ROOT/web/node_modules/@playwright/test" ]; then
  echo "canary: skip live e2e (needs the e2e treasury key at $TREASURY and npm ci in web/)"
else
  echo "canary: live e2e against $BASE (traces of failures in web/test-results-live)"
  # The operator's token (Keychain predicant/OPS_TOKEN, through `secret exec`, never printed)
  # lifts the gateway's per-address rate limits for this run.
  SECRET="$(command -v secret || echo "$HOME/.local/bin/secret")"
  WITH_TOKEN=""
  if [ -x "$SECRET" ] && "$SECRET" check predicant/OPS_TOKEN >/dev/null 2>&1; then WITH_TOKEN="$SECRET exec PREDICANT_OPS_TOKEN=predicant/OPS_TOKEN --"; fi
  # The same token marks the run's market as a test market (POST /v1/ops/test-markets), so the
  # site's lists leave it out (03-create.spec.ts). Without it the run still passes, loudly.
  [ -n "$WITH_TOKEN" ] || echo "canary: WARN no operator token (Keychain predicant/OPS_TOKEN): this run's market won't be marked as a test market and will show in the site's lists"
  e2e=0
  ( cd "$ROOT/web" && PREDICANT_E2E_URL="$BASE" PREDICANT_E2E_TREASURY="$TREASURY" \
       PREDICANT_E2E_SETTLE_MIN="${CANARY_E2E_SETTLE_MIN:-0}" $WITH_TOKEN npx playwright test -c playwright.live.config.ts ) || e2e=$?
  notes="$ROOT/web/test-results-live-state/notes.json"
  unmarked=""
  [ -f "$notes" ] && unmarked=$(python3 -I -c "import json,sys; print(json.load(open(sys.argv[1])).get('unmarked') or '')" "$notes" 2>/dev/null || true)
  if [ -n "$unmarked" ]; then
    echo "canary: WARN ======================================================================" >&2
    echo "canary: WARN the run's market(s) were NOT marked as test markets, so they show in the site's lists: $unmarked" >&2
    echo "canary: WARN mark them: secret exec PREDICANT_OPS_TOKEN=predicant/OPS_TOKEN -- predicant ops tag-test <address>... (see docs/API.md, Test markets)" >&2
    echo "canary: WARN ======================================================================" >&2
  fi
  if [ "$e2e" = 0 ]; then
    ok "live e2e"
  else
    fail "live e2e (npx playwright show-report web/playwright-report-live)"
  fi
fi
