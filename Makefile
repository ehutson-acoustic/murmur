# Murmur: `make` lists the targets.

APP_ID   := dev.sandbox.murmur
APP      := build/Murmur.app
INSTALL  := $(HOME)/Applications/Murmur.app
DATA     := $(HOME)/Library/Application Support/murmur
CLI      := target/release/murmur-cli
MODEL    ?= large-v3-turbo-q5_0
SAY      ?= Um, so I think we should, uh, ship the release on Friday. No wait, actually Monday.
SCRATCH  := build/tmp

.DEFAULT_GOAL := help
.PHONY: help tools setup cert model app install run quit restart cli transcribe try \
        fmt fmt-check lint test check logs config data reset-permissions uninstall clean

help:  ## Show this list
	@awk 'BEGIN {FS = ":.*## "} /^[a-z-]+:.*## / {printf "  \033[1m%-18s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

# --- Setup -------------------------------------------------------------------

tools:
	@command -v cargo >/dev/null || { echo "Install Rust: https://rustup.rs"; exit 1; }
	@command -v swift >/dev/null || { echo "Install Xcode"; exit 1; }
	@command -v cmake >/dev/null || { echo "Install cmake: brew install cmake"; exit 1; }
	@command -v claude >/dev/null || test -x "$(HOME)/.local/bin/claude" \
		|| echo "Note: Claude Code not found; cleanup will be skipped until it is installed."

setup: tools cert model  ## Check the tools, create the signing certificate, download the model
	@echo "Ready. Next: make install"

cert:  ## Create the local code-signing certificate (once per Mac)
	scripts/make-signing-cert.sh

model:  ## Download a whisper model (MODEL=large-v3-turbo-q5_0, base.en, small, ...)
	scripts/download-model.sh $(MODEL)

# --- App ---------------------------------------------------------------------

app:  ## Build build/Murmur.app
	scripts/build-app.sh

install:  ## Build and install to ~/Applications (quits the running copy)
	scripts/build-app.sh --install

run: install  ## Build, install and open the app
	open "$(INSTALL)"

quit:  ## Quit the running app
	-@osascript -e 'quit app id "$(APP_ID)"' 2>/dev/null

restart: quit  ## Quit and reopen the installed app, without building
	@sleep 1
	open "$(INSTALL)"

# --- Engine from the command line --------------------------------------------

cli:  ## Build target/release/murmur-cli
	cargo build --release -p murmur-core

transcribe: cli  ## Transcribe and clean up a file: make transcribe WAV=path.wav
	@test -n "$(WAV)" || { echo "Usage: make transcribe WAV=path.wav"; exit 1; }
	$(CLI) transcribe "$(WAV)"

try: cli  ## Speak SAY="..." with macOS say and run it through the engine
	@mkdir -p $(SCRATCH)
	@say -o $(SCRATCH)/try.wav --data-format=LEI16@16000 "$(SAY)"
	$(CLI) transcribe $(SCRATCH)/try.wav

# --- Checks ------------------------------------------------------------------

fmt:  ## Format the Rust code
	cargo fmt

fmt-check:
	cargo fmt --check

lint:  ## Clippy with warnings as errors
	cargo clippy --release --all-targets -- -D warnings

test:  ## Rust tests
	cargo test --release

check: fmt-check lint test  ## Everything before a commit: fmt, clippy, tests, Swift build
	cargo build --release -p murmur-core
	swift build -c release --package-path app

# --- Data and troubleshooting ------------------------------------------------

logs:  ## Follow the engine log
	@touch "$(DATA)/murmur.log"
	tail -f "$(DATA)/murmur.log"

config:  ## Open the settings file
	open "$(DATA)/config.toml"

data:  ## Open the data folder (config, history, log, models)
	open "$(DATA)"

reset-permissions: quit  ## Forget Murmur's Microphone and Accessibility permissions
	-tccutil reset Microphone $(APP_ID)
	-tccutil reset Accessibility $(APP_ID)

uninstall: quit  ## Remove the app from ~/Applications (keeps your data folder)
	rm -rf "$(INSTALL)"
	@echo "Removed $(INSTALL). Settings, history and models are still in $(DATA)."

clean:  ## Delete build output (Rust, Swift, bundle)
	rm -rf build target app/.build
