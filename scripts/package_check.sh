#!/usr/bin/env bash
# Package all four crates as they would be published, then build them from a
# clean consumer that depends on them by version only. Publishes nothing.
#
#   scripts/package_check.sh [toolchain]   e.g. scripts/package_check.sh 1.85
set -euo pipefail
cd "$(dirname "$0")/.."
toolchain=${1:-}
crates=(cubrid-protocol cubrid-client cubrid-tokio cubrid-pool) # publish order
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

flags=()
for crate in "${crates[@]}"; do flags+=(-p "$crate"); done
# Multi-package verification resolves the unpublished siblings from each other.
CARGO_TARGET_DIR="$work/package-target" cargo package --allow-dirty "${flags[@]}"

mkdir -p "$work/consumer/src"
{
  printf '[package]\nname = "consumer"\nversion = "0.0.0"\nedition = "2021"\n\n[dependencies]\n'
  printf 'cubrid-protocol = "=%s"\n' "$version"
  printf 'cubrid-client = { version = "=%s", features = ["tls"] }\n' "$version"
  printf 'cubrid-tokio = { version = "=%s", features = ["tls"] }\n' "$version"
  printf 'cubrid-pool = { version = "=%s", features = ["tls"] }\n' "$version"
  printf '\n[patch.crates-io]\n'
  for crate in "${crates[@]}"; do
    tar -xzf "$work/package-target/package/$crate-$version.crate" -C "$work"
    printf '%s = { path = "%s" }\n' "$crate" "$work/$crate-$version"
  done
  printf '\n[workspace]\n'
} >"$work/consumer/Cargo.toml"
cat >"$work/consumer/src/main.rs" <<'RUST'
fn main() {
    let dsn = "cubrid://dba:@localhost:33000/testdb";
    let _ = cubrid_protocol::value::Value::from(1);
    let _ = cubrid_client::Client::connect(dsn);
    let _ = async { cubrid_tokio::Client::connect(dsn).await };
    let _ = cubrid_pool::PoolConfig::new(dsn);
}
RUST
(cd "$work/consumer" && CARGO_TARGET_DIR="$work/consumer-target" cargo ${toolchain:++$toolchain} check)

echo "Packaged crates (publish in this order):"
(cd "$work/package-target/package" && for crate in "${crates[@]}"; do sha256sum "$crate-$version.crate"; done)
