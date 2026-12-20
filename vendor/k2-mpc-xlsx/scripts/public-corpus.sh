#!/bin/sh
# The public-corpus job: fetches the files corpus/xlsxwriter.tsv names (scripts/fetch-corpus.sh: by checksum, a
# neutral User-Agent, nothing committed) into DIR, then runs the tests that read them, each by
# name: they are #[ignore]d in a plain run (scripts/not-run.sh names them) and fail without
# XLSX_XLSXWRITER_CORPUS. Any Linux runner with a checkout, what this pack builds with beside it, curl
# and network.
#
#   scripts/public-corpus.sh [DIR]     (default: a new temporary folder)
set -eu
cd "$(dirname "$0")/.."
DIR=${1:-$(mktemp -d)}
sh scripts/fetch-corpus.sh "$DIR"
XLSX_XLSXWRITER_CORPUS=$DIR cargo test -q --locked -p k2-mpc-xlsx --test corpus_xlsxwriter --test live_carrier_corpus \
  --test live_census --test live_formula_identity -- --ignored --exact --nocapture \
  every_file_reads_or_is_refused_as_the_manifest_says \
  every_corpus_file_writes_back_byte_for_byte \
  census_of_shift_blockers \
  formula_identity_over_the_corpus
echo "public corpus: ok"
