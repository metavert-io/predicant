#!/bin/zsh
# Build the prebuilt CLI downloads that the Docker image serves at /cli/:
# macOS arm64 and x86_64 (here, on a Mac) and Linux arm64 (in an arm64 Docker container).
# The image builds Linux x86_64 itself. Output: cli-dist/predicant-<target>.tar.gz + .sha256.
set -euo pipefail
cd "$(dirname "$0")/.."
out=cli-dist
mkdir -p $out

pack() { # pack <binary> <target>
  local tmp; tmp=$(mktemp -d)
  cp "$1" $tmp/predicant
  tar -C $tmp -czf $out/predicant-$2.tar.gz predicant
  (cd $out && shasum -a 256 predicant-$2.tar.gz > predicant-$2.tar.gz.sha256)
  rm -rf $tmp
  echo "packed $2"
}

for t in aarch64-apple-darwin x86_64-apple-darwin; do
  rustup target add $t >/dev/null
  MACOSX_DEPLOYMENT_TARGET=12.0 cargo build --profile server -p predicant-cli --target $t
done
pack target/aarch64-apple-darwin/server/predicant macos-arm64
pack target/x86_64-apple-darwin/server/predicant macos-x86_64

# Linux arm64, in the same Rust image the Dockerfile uses (glibc of Debian bookworm).
docker run --rm --platform linux/arm64 -v "$PWD":/src -v predicant-cli-target:/target -w /src \
  -e CARGO_TARGET_DIR=/target rust:1.99-bookworm \
  sh -c 'cargo build --profile server -p predicant-cli && cp /target/server/predicant /src/cli-dist/predicant-linux-arm64.bin'
pack cli-dist/predicant-linux-arm64.bin linux-arm64
rm -f cli-dist/predicant-linux-arm64.bin
