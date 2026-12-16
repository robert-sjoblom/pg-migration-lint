# =============================================================================
# Makefile -- pg-migration-lint build and test targets
# =============================================================================

IMAGE_NAME    := pg-migration-lint-test
BRIDGE_JAR_IMAGE_NAME := $(IMAGE_NAME)-bridge-jar
CONTAINER_NAME := pgml-bridge-gen
FULL_CHANGELOG_GOLDEN := bridge/src/test/resources/fixtures/full-changelog.expected.json
GENERATED_FULL_CHANGELOG := bridge/target/full-changelog.generated.json

.PHONY: bridge-golden bridge-generate bridge-verify bridge-clean test coverage docs-sync \
	doc-check doc-check-lib doc-check-bin doc-check-lock-tests

# ---------------------------------------------------------------------------
# bridge-golden: Overwrite the golden file full-changelog.expected.json with
#                what the bridge prints for the liquibase-xml fixture repo.
#
# It accepts the output without comparing it. Read the diff before you
# commit it. Nothing else writes this file: `make bridge-verify` and CI
# compare the bridge with the committed one.
#
# Use this after an intended change to the bridge's output or to
# tests/fixtures/repos/liquibase-xml.
# ---------------------------------------------------------------------------
bridge-golden:
	docker build -f Dockerfile.test --target bridge-build -t $(BRIDGE_JAR_IMAGE_NAME) .
	@mkdir -p $(dir $(GENERATED_FULL_CHANGELOG))
	docker run --rm $(BRIDGE_JAR_IMAGE_NAME) \
		java -XX:-UsePerfData -Xlog:disable -Xlog:all=warning:stderr -XX:+DisplayVMOutputToStderr \
		-jar target/liquibase-bridge-1.0.0.jar \
		--changelog /build/tests/fixtures/repos/liquibase-xml/changelog/master.xml \
		> $(GENERATED_FULL_CHANGELOG)
	cp $(GENERATED_FULL_CHANGELOG) $(FULL_CHANGELOG_GOLDEN)
	@echo ""
	@echo "==> $(FULL_CHANGELOG_GOLDEN) regenerated. Review and commit."

# ---------------------------------------------------------------------------
# bridge-generate: Regenerate the golden file as bridge-golden does, then
#                  build everything in Docker and extract the insta
#                  snapshots of the bridge tests to the host for committing.
#
# Use this when:
#   - First-time setup of bridge golden files / snapshots
#   - After changing XML fixtures or bridge Java code
#   - After changing lint rules that affect bridge test output
# ---------------------------------------------------------------------------
bridge-generate: bridge-golden
	docker build -f Dockerfile.test -t $(IMAGE_NAME) .
	@# Remove any leftover container from a previous run
	@docker rm $(CONTAINER_NAME) 2>/dev/null || true
	@# Run with INSTA_UPDATE=always to generate/update snapshots
	docker run --name $(CONTAINER_NAME) $(IMAGE_NAME) \
		sh -c 'INSTA_UPDATE=always cargo test --features bridge-tests --test bridge'
	@# Extract insta snapshots (bridge tests only)
	@mkdir -p tests/snapshots
	docker cp $(CONTAINER_NAME):/app/tests/snapshots/. tests/snapshots/
	docker rm $(CONTAINER_NAME)
	@echo ""
	@echo "==> Snapshots extracted. Review and commit them and the golden file."

# ---------------------------------------------------------------------------
# bridge-verify: Build and run all tests in Docker (CI mode).
#                Assumes golden files / snapshots are already committed.
# ---------------------------------------------------------------------------
bridge-verify:
	docker build -f Dockerfile.test -t $(IMAGE_NAME) .
	docker run --rm $(IMAGE_NAME)

# ---------------------------------------------------------------------------
# bridge-clean: Remove Docker artifacts.
# ---------------------------------------------------------------------------
bridge-clean:
	@docker rm $(CONTAINER_NAME) 2>/dev/null || true
	@docker rmi $(IMAGE_NAME) 2>/dev/null || true
	@docker rmi $(BRIDGE_JAR_IMAGE_NAME) 2>/dev/null || true
	@echo "==> Docker artifacts cleaned."

# ---------------------------------------------------------------------------
# test: Run standard (non-bridge) tests locally, then clippy and doc-check.
# ---------------------------------------------------------------------------
test:
	cargo test
	cargo clippy -- -D warnings
	$(MAKE) doc-check

# ---------------------------------------------------------------------------
# doc-check: Build the docs with warnings denied, so a broken intra-doc link
#            fails here before it fails in CI.
#
# These three targets are the only copy of the commands. The `Build docs`
# steps of .github/workflows/ci.yml, `make test` and the CMD of
# Dockerfile.test all run them from here.
# ---------------------------------------------------------------------------
doc-check: doc-check-lib doc-check-bin doc-check-lock-tests

# --document-private-items checks the links in private items' docs too, and
# rustdoc still reports a public item of the library that links to a private
# one.
doc-check-lib:
	RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --document-private-items --features bridge-tests,docgen

# cargo doc skips the binary, which has the library's name. -q keeps cargo's
# warning about that shared name ("output filename collision") out of the
# log; rustdoc's own warnings still print.
doc-check-bin:
	cargo rustdoc -q --bin pg-migration-lint --features bridge-tests,docgen -- --document-private-items -D warnings

# verify/lock-tests is a standalone package, so the two targets above do not
# cover it.
doc-check-lock-tests:
	RUSTDOCFLAGS="-D warnings" cargo doc --manifest-path verify/lock-tests/Cargo.toml --no-deps --document-private-items

# ---------------------------------------------------------------------------
# coverage: Generate an HTML code coverage report using cargo-llvm-cov.
#           Requires: cargo install cargo-llvm-cov
#           Opens the report in the default browser when done.
# ---------------------------------------------------------------------------
# ---------------------------------------------------------------------------
# docs-sync: Sync generated rules doc from insta snapshot to docs/rules.md.
#            Run after `cargo insta review` to accept snapshot changes.
# ---------------------------------------------------------------------------
docs-sync:
	@sed '1,/^---$$/d' src/snapshots/pg_migration_lint__docgen__tests__rules_md.snap > docs/rules.md
	@echo "==> docs/rules.md updated from snapshot."

coverage:
	cargo llvm-cov --html --output-dir $(HOME)/Downloads/pg-migration-lint-coverage
	@chmod -R a+rX $(HOME)/Downloads/pg-migration-lint-coverage
	@echo ""
	@echo "==> Coverage report: $(HOME)/Downloads/pg-migration-lint-coverage/html/index.html"
	@xdg-open $(HOME)/Downloads/pg-migration-lint-coverage/html/index.html 2>/dev/null || true
