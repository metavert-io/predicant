#!/bin/zsh
# Install the nightly wallet smoke tests (Predicant Tier 2) as a launchd agent for this user.
#
# What it does:
#   - clones github.com/metavert-io/predicant into ~/.cache/predicant-e2e-wallets/repo (if missing);
#   - writes ~/Library/LaunchAgents/com.metavert.predicant-e2e-wallets.plist, which runs
#     web/e2e-wallets/nightly.sh from that clone every day at 04:40 local time;
#   - loads it with launchctl (no sudo: it's a per-user agent).
# Each run is headless (no window, no prompt), spends a little devnet SOL from
# ~/.config/predicant/devnet/e2e-treasury.json and sweeps the rest back, and writes
# ~/Library/Logs/predicant-e2e-wallets/<UTC time>/summary.md (latest/ points at the newest).
# A failing run exits non-zero; launchd records it (launchctl print gui/$UID/com.metavert.predicant-e2e-wallets).
#
# Run now, once installed:  launchctl kickstart gui/$(id -u)/com.metavert.predicant-e2e-wallets
#
# Undo (only if you want it gone):
#   launchctl bootout gui/$(id -u)/com.metavert.predicant-e2e-wallets
#   rm ~/Library/LaunchAgents/com.metavert.predicant-e2e-wallets.plist
#   rm -rf ~/.cache/predicant-e2e-wallets ~/Library/Logs/predicant-e2e-wallets   # clone, extensions, logs
set -eu
setopt pipefail
LABEL=com.metavert.predicant-e2e-wallets
CLONE="$HOME/.cache/predicant-e2e-wallets/repo"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
REF="${PREDICANT_E2E_REF:-origin/main}"

if [[ ! -d "$CLONE/.git" ]]; then
  mkdir -p "${CLONE:h}"
  git clone -q https://github.com/metavert-io/predicant.git "$CLONE"
fi
git -C "$CLONE" fetch -q origin
if ! git -C "$CLONE" cat-file -e "$REF:web/e2e-wallets/nightly.sh" 2>/dev/null; then
  echo "$REF has no web/e2e-wallets/nightly.sh yet (is the pull request merged?)." >&2
  exit 1
fi
mkdir -p "$HOME/Library/LaunchAgents" "$HOME/Library/Logs/predicant-e2e-wallets"

# The plist template from the clone at the ref, with this user's home and the ref filled in.
git -C "$CLONE" show "$REF:web/e2e-wallets/$LABEL.plist" | sed -e "s|__HOME__|$HOME|g" -e "s|__REF__|$REF|g" > "$PLIST"

plutil -lint "$PLIST"
launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
launchctl bootstrap "gui/$(id -u)" "$PLIST"
echo "Installed $LABEL: daily at 04:40. Logs: ~/Library/Logs/predicant-e2e-wallets/latest/summary.md"
