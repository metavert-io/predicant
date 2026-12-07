#!/bin/sh
# Writes llms-full.txt: Predicant's main docs in one plain-text file for LLMs
# (the llms.txt convention's "full" companion), served at /llms-full.txt.
#   sh scripts/build-llms-full.sh <out file>      (run from the repository root)
# The Dockerfile runs it; web/public/llms.txt links to the result.
set -eu
out="${1:?usage: build-llms-full.sh <out file>}"
{
  echo "# Predicant: full documentation"
  echo
  echo "> The main docs of Predicant (https://predicant.metavert.io, source https://github.com/metavert-io/predicant) in one file."
  echo "> Index: https://predicant.metavert.io/llms.txt. Agent skill file: https://predicant.metavert.io/skill.md."
  for f in README.md docs/API.md docs/ARCHITECTURE.md docs/MARKET-POLICY.md docs/BUILDING-ON-PREDICANT.md; do
    echo
    echo "---"
    echo
    echo "<!-- source: https://github.com/metavert-io/predicant/blob/main/$f -->"
    echo
    cat "$f"
  done
} > "$out"
