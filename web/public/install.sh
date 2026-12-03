#!/bin/sh
# Install the Predicant CLI (devnet): curl -fsSL https://predicant.metavert.io/install.sh | sh
#
# Downloads the prebuilt `predicant` for this machine (macOS or Linux, arm64 or x86_64),
# checks its SHA-256 against the published one, and installs it in ~/.local/bin
# (or $PREDICANT_INSTALL_DIR). Nothing else on the machine changes.
set -eu

BASE="${PREDICANT_DOWNLOAD:-https://predicant.metavert.io/cli}"
DIR="${PREDICANT_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
die() { printf 'predicant install: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)               target=macos-arm64 ;;
  Darwin-x86_64)              target=macos-x86_64 ;;
  Linux-x86_64 | Linux-amd64) target=linux-x86_64 ;;
  Linux-aarch64 | Linux-arm64) target=linux-arm64 ;;
  *) die "no prebuilt CLI for $(uname -s) $(uname -m); build it from source: cargo install --git https://github.com/metavert-io/predicant predicant-cli" ;;
esac

command -v curl >/dev/null 2>&1 || die "curl is needed"
command -v tar >/dev/null 2>&1 || die "tar is needed"
if command -v sha256sum >/dev/null 2>&1; then sum() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then sum() { shasum -a 256 "$1" | cut -d' ' -f1; }
else die "sha256sum or shasum is needed to check the download"; fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

file="predicant-$target.tar.gz"
say "Downloading $file"
curl -fsSL "$BASE/$file" -o "$tmp/$file" || die "download failed: $BASE/$file"
curl -fsSL "$BASE/$file.sha256" -o "$tmp/$file.sha256" || die "checksum download failed"
want="$(cut -d' ' -f1 < "$tmp/$file.sha256")"
got="$(sum "$tmp/$file")"
[ -n "$want" ] && [ "$want" = "$got" ] || die "checksum mismatch (expected $want, got $got); not installing"

tar -xzf "$tmp/$file" -C "$tmp"
mkdir -p "$DIR"
mv "$tmp/predicant" "$DIR/predicant"
chmod 755 "$DIR/predicant"

say "Installed $("$DIR/predicant" --version) to $DIR/predicant"
case ":$PATH:" in
  *":$DIR:"*) ;;
  *) say ""; say "Add it to your PATH:  export PATH=\"$DIR:\$PATH\"" ;;
esac
say ""
say "Next (devnet; nothing has value):"
say "  predicant wallet new        # a wallet of your own"
say "  predicant faucet claim      # 100 pUSDC, once an hour"
say "  devnet SOL for fees:        https://faucet.solana.com"
say "  predicant markets           # what's trading"
