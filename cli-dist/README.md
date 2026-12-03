# Prebuilt CLI downloads

`scripts/build-cli-dist.sh` puts the macOS (Apple silicon and Intel) and Linux arm64
builds of the `predicant` CLI here as `predicant-<os>-<arch>.tar.gz` with a `.sha256`
next to each. They are not committed. The Docker image adds the Linux x86_64 build
from its own compile and serves everything at `/cli/`; `web/public/install.sh`
(served at `/install.sh`) picks the right one for the machine and checks its hash.
