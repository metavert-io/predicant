#!/bin/sh
# Tests web/public/install.sh offline (file:// URLs): it installs a download whose checksum
# matches both the site's and GitHub's lists, and refuses one that GitHub's list or
# PREDICANT_SHA256 disagrees with.   sh scripts/test-install.sh
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT INT TERM

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) target=macos-arm64 ;; Darwin-x86_64) target=macos-x86_64 ;;
  Linux-x86_64 | Linux-amd64) target=linux-x86_64 ;; Linux-aarch64 | Linux-arm64) target=linux-arm64 ;;
esac
file="predicant-$target.tar.gz"
if command -v sha256sum >/dev/null 2>&1; then sum() { sha256sum "$1" | cut -d' ' -f1; }; else sum() { shasum -a 256 "$1" | cut -d' ' -f1; }; fi

mkdir -p "$work/site" "$work/bin"
printf '#!/bin/sh\necho "predicant 0.0.0-test"\n' > "$work/bin/predicant"
chmod 755 "$work/bin/predicant"
tar -C "$work/bin" -czf "$work/site/$file" predicant
good="$(sum "$work/site/$file")"
echo "$good  $file" > "$work/site/$file.sha256"

run() { # run <sums-file-content> [env...]; prints the installer's exit code
  printf '%s\n' "$1" > "$work/SHA256SUMS"
  shift
  rm -rf "$work/dir"
  env PREDICANT_DOWNLOAD="file://$work/site" PREDICANT_SUMS_URL="file://$work/SHA256SUMS" PREDICANT_INSTALL_DIR="$work/dir" "$@" \
    sh "$root/web/public/install.sh" > "$work/out" 2>&1 && echo 0 || echo 1
}
fail=0
check() { # check <name> <want-exit> <got-exit>
  if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1 (exit $3, wanted $2)"; cat "$work/out"; fail=1; fi
}

check "installs when the site and GitHub agree" 0 "$(run "$good  $file")"
[ -x "$work/dir/predicant" ] || { echo "FAIL nothing installed"; fail=1; }
check "refuses when GitHub's checksum differs" 1 "$(run "0000000000000000000000000000000000000000000000000000000000000000  $file")"
[ -e "$work/dir/predicant" ] && { echo "FAIL installed despite a mismatch"; fail=1; }
check "installs with a note when GitHub lists nothing for this target" 0 "$(run "$good  predicant-other.tar.gz")"
check "refuses when PREDICANT_SHA256 differs" 1 "$(run "$good  $file" PREDICANT_SHA256=abc)"
check "installs when PREDICANT_SHA256 matches" 0 "$(run "$good  $file" PREDICANT_SHA256="$good")"
exit $fail
