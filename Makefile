.PHONY: build test lint fmt check clippy audit clean integration doctor try csql docker-down

# Build all crates
build:
	cargo build --workspace

# Run all tests
test:
	cargo test --workspace

# Run tests with coverage (requires cargo-tarpaulin)
test-cov:
	@which cargo-tarpaulin > /dev/null 2>&1 && cargo tarpaulin --workspace --out html || echo "cargo-tarpaulin not installed (cargo install cargo-tarpaulin)"

# Run integration tests (requires CUBRID)
integration:
	cargo test --workspace -- --ignored

# Check formatting
fmt:
	cargo fmt --all

# Check formatting (CI mode)
fmt-check:
	cargo fmt --all -- --check

# Run clippy
clippy:
	cargo clippy --workspace -- -D warnings

# Full lint check
lint: fmt-check clippy

# Full check (format + clippy + test)
check: lint test

# Security audit
audit:
	@which cargo-audit > /dev/null 2>&1 && cargo audit || echo "cargo-audit not installed (cargo install cargo-audit)"

# Clean build artifacts
clean:
	cargo clean

# Doctor check
doctor:
	@echo "=== Rust Environment ==="
	@rustc --version
	@cargo --version
	@echo ""
	@echo "=== Tools ==="
	@which cargo-tarpaulin > /dev/null 2>&1 && echo "✓ cargo-tarpaulin" || echo "✗ cargo-tarpaulin (optional: cargo install cargo-tarpaulin)"
	@which cargo-audit > /dev/null 2>&1 && echo "✓ cargo-audit" || echo "✗ cargo-audit (optional: cargo install cargo-audit)"

# Local CUBRID in Docker. CUBRID_TEST_PORT and CUBRID_VERSION choose the port and the image.
CUBRID_TEST_PORT ?= 33000
LAB_COMPOSE = CUBRID_TEST_PORT=$(CUBRID_TEST_PORT) docker compose
CSQL = $(LAB_COMPOSE) exec -T --user cubrid cubrid csql -u dba testdb
# Pass SQL on as typed: without $(value) and unexport, Make would expand "$(...)" in the
# statement and could run it as a command on this machine.
export LAB_SQL = $(value SQL)
unexport SQL

try: ## Start CUBRID in Docker, wait until it answers and run a first query
	$(LAB_COMPOSE) up -d --wait
	@$(CSQL) -c "SELECT VERSION()"

csql: ## Open CUBRID's own SQL shell, or run one statement with SQL="..."
ifdef SQL
	@$(CSQL) -c "$$LAB_SQL"
else
	@$(LAB_COMPOSE) exec --user cubrid cubrid csql -u dba testdb
endif

docker-down: ## Stop CUBRID and keep the data
	$(LAB_COMPOSE) down
