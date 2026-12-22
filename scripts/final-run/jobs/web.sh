# final-run web job: one vitest shard in one brand (no Rust build needed).
#
# env FR_BRAND=k2|k5, FR_PART=I/N (shard 1 also runs the web typecheck), or
#     FR_FILES="a.test.ts b.test.tsx" (a targeted run: only those files).
# The brand of the renderer is a generated file (src/renderer/lib/
# brand.generated.ts, from scripts/brand-values.mjs), not the environment:
# K5 writes it from brand/k5 first and checks that it says k5.
# Out: fr-out/vitest.json (vitest's JSON reporter) and "FR WEB" lines.
# As the K5 suite's base runs were made: the base's
# zone, so shown clock times compare (FR_TZ to change it), and whole values in
# error lines (vitest cuts them at 40 characters otherwise), so a red compares
# with the base by its first error line.
export NO_COLOR=1 NODE_OPTIONS=--max-old-space-size=4096 TZ="${FR_TZ:-America/Denver}"
unset FORCE_COLOR
fr_brand "${FR_BRAND:?}"
bun install --frozen-lockfile > "$HOME/i.log" 2>&1 || { tail -20 "$HOME/i.log"; fr_die "bun install failed"; }
if [ "$FR_BRAND" = k5 ]; then
    node scripts/brand-values.mjs renderer > "$HOME/b.log" 2>&1 || { tail -20 "$HOME/b.log"; fr_die "brand-values failed"; }
fi
grep -q "BRAND_ID: string = '$FR_BRAND'" src/renderer/lib/brand.generated.ts || fr_die "the renderer's brand is not $FR_BRAND"
fr_say "WEB brand $FR_BRAND confirmed in brand.generated.ts"
if [ -z "${FR_FILES:-}" ] && [ "${FR_PART%%/*}" = 1 ]; then
    t=$SECONDS
    if bun run typecheck:web > "$HOME/tc.log" 2>&1; then fr_say "WEB TYPECHECK pass $((SECONDS - t))s"
    else fr_say "WEB TYPECHECK fail $((SECONDS - t))s"; tail -30 "$HOME/tc.log"; fr_red; fi
fi
cat > vitest.final-run.config.ts <<'TS'
import { mergeConfig } from 'vitest/config'
import base from './vitest.config'
export default mergeConfig(base as never, { test: { chaiConfig: { truncateThreshold: 0 } } })
TS
t=$SECONDS
SEL=(--shard="${FR_PART:-1/1}")
[ -n "${FR_FILES:-}" ] && read -r -a SEL <<< "$FR_FILES"
npx vitest run --config vitest.final-run.config.ts "${SEL[@]}" --minWorkers=1 --maxWorkers="$FR_CPUS" --reporter=default --reporter=json \
    --outputFile.json="$FR_OUT/vitest.json" > "$HOME/v.log" 2>&1
rc=$?
[ "$rc" = 0 ] || fr_red
fr_say "WEB VITEST rc=$rc secs=$((SECONDS - t)) | $(grep -E '^ +Tests ' "$HOME/v.log" | tail -1 | sed -E 's/^ +//')"
grep -E 'Unhandled|Errors ' "$HOME/v.log" | head -5 | sed 's/^/FR WEB NOTE /'
[ -s "$FR_OUT/vitest.json" ] || { tail -40 "$HOME/v.log"; fr_die "vitest wrote no JSON"; }
fr_say "JOB DONE web after ${SECONDS}s (exit $FR_RC)"
exit "$FR_RC"
