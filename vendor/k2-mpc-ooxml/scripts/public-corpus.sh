#!/bin/sh
# The public-corpus job: fetches the files corpus/xlsxwriter.tsv names (scripts/fetch-corpus.sh: by checksum, a
# neutral User-Agent, nothing committed) into DIR, then runs the tests that read them, each by
# name: they are #[ignore]d in a plain run (scripts/not-run.sh names them) and fail without
# OOXML_XLSXWRITER_CORPUS. Any Linux runner with a checkout, what this pack builds with beside it, curl
# and network.
#
#   scripts/public-corpus.sh [DIR]     (default: a new temporary folder)
set -eu
cd "$(dirname "$0")/.."
DIR=${1:-$(mktemp -d)}
sh scripts/fetch-corpus.sh "$DIR"
OOXML_XLSXWRITER_CORPUS=$DIR cargo test -q --locked -p k2-mpc-opc --test corpus_xlsxwriter -- --ignored --exact --nocapture \
  the_xlsxwriter_set_round_trips_and_merges
echo "public corpus: ok"
