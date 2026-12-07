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
# Cargo puts the builds under CARGO_TARGET_DIR when it is set; packing ./target would ship an old binary.
tdir="${CARGO_TARGET_DIR:-target}"
pack "$tdir/aarch64-apple-darwin/server/predicant" macos-arm64
pack "$tdir/x86_64-apple-darwin/server/predicant" macos-x86_64

# Linux arm64, in the same Rust image the Dockerfile uses (glibc of Debian bookworm). The source goes in
# as a build context, so this works without sharing folders with the Docker VM.
docker build --platform linux/arm64 -f scripts/cli-arm64.Dockerfile -t predicant-cli-arm64 .
cid=$(docker create --platform linux/arm64 predicant-cli-arm64)
docker cp "$cid:/predicant" cli-dist/predicant-linux-arm64.bin
docker rm "$cid" >/dev/null
# The image holds the whole Rust build (several GB on the Docker VM's disk); only the binary is kept.
docker rmi predicant-cli-arm64 >/dev/null
pack cli-dist/predicant-linux-arm64.bin linux-arm64
rm -f cli-dist/predicant-linux-arm64.bin
