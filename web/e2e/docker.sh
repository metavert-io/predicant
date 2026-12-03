#!/usr/bin/env bash
# Run the end-to-end tests in the Playwright image CI uses (Linux), so screenshots
# are compared with the baselines CI renders. Arguments go to `playwright test`:
#   web/e2e/docker.sh                       # everything, screenshots compared
#   web/e2e/docker.sh --update-snapshots    # rewrite the baselines (then review them)
#   web/e2e/docker.sh e2e/visual.spec.ts    # one file
# The demo is built on this machine; the repository (with that build) is copied in
# (no bind mount; node_modules are installed there as Linux builds), and the baselines
# and the report are copied back out to web/e2e/__screenshots__ and web/playwright-report.
set -euo pipefail
IMAGE="${PLAYWRIGHT_IMAGE:-mcr.microsoft.com/playwright:v1.65.2-noble@sha256:d25b33f3d4d72b7cdc149823ebe8ced8df5d9cd2ceb543cfc92e1bfac071d2e5}"
web="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$web/.." && pwd)"
name="predicant-e2e-$$"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT

# The demo is built here and copied in: faster, and esbuild needs no Linux build.
(cd "$web" && VITE_MOCK=1 npx vite build --outDir dist-e2e --emptyOutDir --logLevel warn)

# The machine's own architecture: under x86 emulation on Apple silicon Chromium aborts.
# The baselines are CI's (x86-64) renders; an arm64 render may differ by a few pixels.
platform=()
[ -n "${PREDICANT_E2E_PLATFORM:-}" ] && platform=(--platform "$PREDICANT_E2E_PLATFORM")
docker create --name "$name" ${platform[@]+"${platform[@]}"} --ipc=host -e CI=1 -e PREDICANT_E2E_PREBUILT=1 -w /w/web "$IMAGE" bash -c '
  set -euo pipefail
  npm ci --no-audit --no-fund >/dev/null
  npx playwright test "$@"
' bash "$@" >/dev/null
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --no-acls -C "$repo" --exclude=./target --exclude=./.git --exclude='./web/node_modules' --exclude='./web/dist' --exclude='./web/dist-mock' --exclude='./web/dist-swarm' \
  --exclude='./web/test-results' --exclude='./web/playwright-report' -cf - . | docker cp - "$name":/w
status=0
docker start -a "$name" || status=$?
rm -rf "$web/playwright-report"
docker cp "$name":/w/web/playwright-report "$web/playwright-report" >/dev/null 2>&1 || true
if printf '%s\n' "$@" | grep -q -- '--update-snapshots'; then
  rm -rf "$web/e2e/__screenshots__"
  docker cp "$name":/w/web/e2e/__screenshots__ "$web/e2e/__screenshots__"
fi
exit "$status"
