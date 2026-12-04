#!/bin/zsh
# Nightly wallet smoke tests (Tier 2): the live site with the real Phantom, Solflare and Backpack
# extensions, headless, on this Mac. Run by launchd (com.metavert.predicant-e2e-wallets, installed
# by install-nightly.sh); safe to run by hand too.
#
# - Works in its own clone (PREDICANT_E2E_CLONE, default ~/.cache/predicant-e2e-wallets/repo),
#   reset to PREDICANT_E2E_REF (default origin/main) each run, so it never touches a working copy.
# - Writes everything to ~/Library/Logs/predicant-e2e-wallets/<UTC time>/ (run.log, summary.md,
#   report.json, the HTML report, traces, screenshots) and points "latest" at it; keeps 30 runs.
# - Alerts rather than blocks: it writes summary.md and exits non-zero when anything failed.
# - Always headless; nothing opens a window or asks macOS for anything (see fixtures.ts).
set -u
CLONE="${PREDICANT_E2E_CLONE:-$HOME/.cache/predicant-e2e-wallets/repo}"
REF="${PREDICANT_E2E_REF:-origin/main}"
LOGS="${PREDICANT_E2E_LOGS:-$HOME/Library/Logs/predicant-e2e-wallets}"
export PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:$PATH"

if [[ -z "${PREDICANT_E2E_UPDATED:-}" ]]; then
  # Bring the clone up to date, then run its copy of this script.
  if [[ ! -d "$CLONE/.git" ]]; then
    mkdir -p "${CLONE:h}" && git clone -q https://github.com/metavert-io/predicant.git "$CLONE" || exit 2
  fi
  git -C "$CLONE" fetch -q origin || exit 2
  git -C "$CLONE" checkout -q --detach "$REF" || exit 2
  git -C "$CLONE" reset -q --hard "$REF" || exit 2
  PREDICANT_E2E_UPDATED=1 exec /bin/zsh "$CLONE/web/e2e-wallets/nightly.sh" "$@"
fi

STAMP="$(date -u +%Y-%m-%dT%H%MZ)"
OUT="$LOGS/$STAMP"
mkdir -p "$OUT"
ln -sfn "$OUT" "$LOGS/latest"
cd "$CLONE/web" || exit 2
{
  echo "predicant e2e-wallets $STAMP at $(git -C "$CLONE" rev-parse --short HEAD)"
  # Dependencies only when the lock file changed since the last install.
  LOCK_SUM="$(shasum package-lock.json | cut -c1-40)"
  if [[ ! -d node_modules || "$(cat node_modules/.lock-sum 2>/dev/null)" != "$LOCK_SUM" ]]; then
    npm ci --no-audit --no-fund && echo "$LOCK_SUM" > node_modules/.lock-sum
  fi
  npx playwright install chromium
  npx tsx e2e-wallets/extensions.ts check
} > "$OUT/run.log" 2>&1

PREDICANT_WALLETS_OUT="$OUT" npx playwright test -c e2e-wallets/playwright.config.ts "$@" >> "$OUT/run.log" 2>&1
CODE=$?
npx tsx e2e-wallets/summarize.ts "$OUT" "$CODE" > /dev/null 2>> "$OUT/run.log"
SUMMARY=$?

# Keep the newest 30 runs.
runs=("$LOGS"/20*Z(N/On))
for old in "${(@)runs[31,-1]}"; do rm -rf -- "$old"; done
[[ $CODE -eq 0 && $SUMMARY -eq 0 ]] && exit 0
echo "wallet smoke tests failed: see $OUT/summary.md" >&2
exit 1
