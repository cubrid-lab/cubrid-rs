#!/usr/bin/env bash
# Run the statements of crates/cubrid-client/tests/jdbc/cases.txt on one server with the
# CUBRID JDBC driver and with this driver, and compare types, values, row counts and error
# codes. Fails on a difference that is not in expected_differences.txt, and on a listed one
# that is gone.
#
#   scripts/jdbc_compare.sh <cubrid_jdbc.jar> [host:port/database]
#
# Needs a JDK (11 or later) and a disposable database: the tables rs_jdbc and
# rs_jdbc_child are dropped and created. Connects as dba without a password.
# The driver is in every CUBRID server, in $CUBRID/jdbc/cubrid_jdbc.jar.
set -euo pipefail
[[ $# -ge 1 && -f $1 ]] || { echo "usage: $0 <cubrid_jdbc.jar> [host:port/database]" >&2; exit 2; }
jar=$(realpath "$1")
server=${2:-localhost:33000/testdb}
cd "$(dirname "$0")/.."
dir=crates/cubrid-client/tests/jdbc
out=$(mktemp -d)

java --version | head -n 1
java -Dfile.encoding=UTF-8 -Duser.timezone=UTC -cp "$jar" "$dir/JdbcCompare.java" \
  "jdbc:cubrid:${server/\//:}:::?charset=UTF-8" dba "$dir/cases.txt" > "$out/jdbc"
cargo run --quiet -p cubrid-client --example jdbc_compare -- \
  "cubrid://dba:@$server" "$dir/cases.txt" > "$out/rust"
echo "cubrid-rs: $(git describe --always --dirty --exclude "*" 2>/dev/null || echo unknown)"

# Both have to report every case, or an empty result would pass.
cases=$(grep -c '^[^#]*: ' "$dir/cases.txt")
setup=$(grep -c '^setup: ' "$dir/cases.txt")
for side in jdbc rust; do
  lines=$(wc -l < "$out/$side")
  [[ $lines -eq $((cases - setup)) ]] || {
    echo "$side reported $lines of $((cases - setup)) cases" >&2
    exit 1
  }
done

diff -U0 "$out/jdbc" "$out/rust" | sed -n '4,$p' | grep '^[-+]' > "$out/found" || true
grep '^[-+]' "$dir/expected_differences.txt" > "$out/expected"
if ! diff "$out/expected" "$out/found"; then
  echo "The lines marked > are new differences, those marked < are listed and gone." >&2
  echo "In them, - is JDBC and + is this driver. All results: $out" >&2
  exit 1
fi
echo "Compared $((cases - setup)) statements: $(grep -c '^-' "$out/expected") listed differences, no others."
