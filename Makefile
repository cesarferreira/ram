.DEFAULT_GOAL := help
.PHONY: help dev demo build build-release run install install-release uninstall test ci check fmt lint gif release patch minor major clean

# Cargo's output directory: ./target unless CARGO_TARGET_DIR moves it.
CARGO_TARGET_DIR ?= target
BIN := $(abspath $(CARGO_TARGET_DIR))/release/ram
# Where `make install` puts the binary: ~/.local/bin unless PREFIX says otherwise.
PREFIX ?= $(HOME)/.local
BINDIR := $(PREFIX)/bin
# The fonts `make gif` draws with: any monospace TTF files.
GIF_FONT ?= DejaVuSansMono.ttf
GIF_FONT_BOLD ?= DejaVuSansMono-Bold.ttf
GIF_TMP := $(CARGO_TARGET_DIR)/ram-gif
LEVEL ?= minor

help: ## List the targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-z-]+:.*## / {printf "  \033[1m%-16s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

dev: ## Show this machine's memory (debug build)
	cargo run

demo: ## Replay the scripted scenario (debug build)
	cargo run -- --demo

build: ## Build a debug binary
	cargo build

build-release: ## Build the release binary
	cargo build --release

run: build-release ## Show this machine's memory with the release binary
	$(BIN)

install: build-release ## Install the binary to ~/.local/bin (or PREFIX=/usr/local)
	install -d $(BINDIR)
	install -m 755 $(BIN) $(BINDIR)/ram
	@echo "installed $(BINDIR)/ram"

install-release: ## Install the release binary with cargo install, to ~/.cargo/bin
	CARGO_INCREMENTAL=0 cargo install --path . --locked --force

uninstall: ## Remove the installed binary
	rm -f $(BINDIR)/ram

test: ## Run the tests (needs cargo-nextest)
	cargo nextest run --no-tests=pass

ci: lint test ## Mirror the CI workflow: fmt check, clippy, tests

check: ## cargo check and clippy
	cargo check
	cargo clippy --all-targets -- -D warnings

fmt: ## Format the code
	cargo fmt

lint: ## Check formatting and run clippy
	cargo fmt -- --check
	cargo clippy --all-targets -- -D warnings

gif: build-release ## Record assets/ram.gif from --demo (needs Pillow and ffmpeg)
	rm -rf $(GIF_TMP) && mkdir -p $(GIF_TMP)
	$(BIN) --record $(GIF_TMP)/frames.jsonl
	GIF_FONT=$(GIF_FONT) GIF_FONT_BOLD=$(GIF_FONT_BOLD) python3 scripts/gif.py $(GIF_TMP)/frames.jsonl $(GIF_TMP)/png
	ffmpeg -loglevel error -y -framerate 12 -i $(GIF_TMP)/png/f%04d.png -vf "palettegen=max_colors=128:stats_mode=diff" $(GIF_TMP)/palette.png
	ffmpeg -loglevel error -y -framerate 12 -i $(GIF_TMP)/png/f%04d.png -i $(GIF_TMP)/palette.png -lavfi "paletteuse=dither=none:diff_mode=rectangle" -loop 0 assets/ram.gif

release: ## Bump, regenerate CHANGELOG.md, publish to crates.io, tag and push (LEVEL=patch|minor|major; needs cargo-release + git-cliff)
	cargo release $(LEVEL) --execute --no-confirm

patch: ## Release the next patch version: 0.2.0 -> 0.2.1
	@$(MAKE) release LEVEL=patch

minor: ## Release the next minor version: 0.2.0 -> 0.3.0
	@$(MAKE) release LEVEL=minor

major: ## Release the next major version: 0.2.0 -> 1.0.0
	@$(MAKE) release LEVEL=major

clean: ## Remove the build output
	cargo clean
