set -euo pipefail
export CARGO_BUILD_JOBS=4 CARGO_INCREMENTAL=1 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
RUSTFLAGS=""; if command -v ld.lld >/dev/null; then RUSTFLAGS="-C link-arg=-fuse-ld=lld"; fi; export RUSTFLAGS
hostname; ldd --version | sed -n 1p; rm -rf out; mkdir -p out
cargo build --locked --release -p k5c-svc -p k5c --bin k5c-svc --bin k5c > out/build.txt 2>&1 || { grep -n "^error\|^warning" out/build.txt; tail -60 out/build.txt; exit 1; }
tail -2 out/build.txt
T=${CARGO_TARGET_DIR:-target}/release
for b in k5c-svc k5c; do cp "$T/$b" "out/$b"; strip "out/$b"; done
git rev-parse HEAD; ls -l out; (cd out && sha256sum k5c-svc k5c | tee SHA256SUMS); ldd out/k5c-svc out/k5c || true
