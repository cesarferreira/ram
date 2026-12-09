.DEFAULT_GOAL := help
.PHONY: help deps dev demo test build run run-demo install uninstall gif release patch minor major clean

BIN := build/ram
# Where `make install` puts the binary: ~/.local/bin unless PREFIX says otherwise.
PREFIX ?= $(HOME)/.local
BINDIR := $(PREFIX)/bin
# The fonts `make gif` draws with: any monospace TTF files.
GIF_FONT ?= DejaVuSansMono.ttf
GIF_FONT_BOLD ?= DejaVuSansMono-Bold.ttf
GIF_TMP := build/gif

help: ## List the targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-z-]+:.*## / {printf "  \033[1m%-10s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

node_modules: package.json package-lock.json
	npm install
	@touch node_modules

deps: node_modules ## Install npm dependencies

dev: node_modules ## Show this machine's memory with Node
	node ram.ts

demo: node_modules ## Replay the scripted scenario with Node
	node ram.ts --demo

test: node_modules ## Run the tests
	npm test

$(BIN): node_modules *.ts
	npx scriptc build ram.ts -o $(BIN)

build: $(BIN) ## Build the native binary into build/ram

run: $(BIN) ## Show this machine's memory with the native binary
	./$(BIN)

run-demo: $(BIN) ## Replay the scripted scenario with the native binary
	./$(BIN) --demo

install: $(BIN) ## Install the binary to ~/.local/bin (or PREFIX=/usr/local)
	install -d $(BINDIR)
	install -m 755 $(BIN) $(BINDIR)/ram
	@echo "installed $(BINDIR)/ram"

uninstall: ## Remove the installed binary
	rm -f $(BINDIR)/ram

gif: node_modules ## Record assets/ram.gif from --demo (needs Pillow and ffmpeg)
	rm -rf $(GIF_TMP) && mkdir -p $(GIF_TMP)
	node scripts/gif-frames.ts $(GIF_TMP)/frames.jsonl
	GIF_FONT=$(GIF_FONT) GIF_FONT_BOLD=$(GIF_FONT_BOLD) python3 scripts/gif.py $(GIF_TMP)/frames.jsonl $(GIF_TMP)/png
	ffmpeg -loglevel error -y -framerate 12 -i $(GIF_TMP)/png/f%04d.png -vf "palettegen=max_colors=128:stats_mode=diff" $(GIF_TMP)/palette.png
	ffmpeg -loglevel error -y -framerate 12 -i $(GIF_TMP)/png/f%04d.png -i $(GIF_TMP)/palette.png -lavfi "paletteuse=dither=none:diff_mode=rectangle" -loop 0 assets/ram.gif

release: node_modules ## Tag and publish a release: make release VERSION=x.y.z [DRY_RUN=1]
	@DRY_RUN=$(DRY_RUN) scripts/release.sh "$(VERSION)"

patch: node_modules ## Release the next patch version: 0.1.0 -> 0.1.1 [DRY_RUN=1]
	@DRY_RUN=$(DRY_RUN) scripts/release.sh patch

minor: node_modules ## Release the next minor version: 0.1.0 -> 0.2.0 [DRY_RUN=1]
	@DRY_RUN=$(DRY_RUN) scripts/release.sh minor

major: node_modules ## Release the next major version: 0.1.0 -> 1.0.0 [DRY_RUN=1]
	@DRY_RUN=$(DRY_RUN) scripts/release.sh major

clean: ## Remove the build output
	rm -rf build
