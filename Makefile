# Winter City - common tasks. Run `make help` for the list.

CARGO    ?= cargo
BIN      := target/release/winter-city
PREFIX   ?= $(HOME)/.local
SNAP_DIR ?= snapshots
# Fixed seed so snapshots are comparable between runs.
SNAP_SEED ?= 1234
# Extra arguments for `make run`, e.g. make run ARGS="--seed 42"
ARGS     ?=

.DEFAULT_GOAL := build
.PHONY: help build debug run run-new run-window windows run-windows snapshot-gpu test fmt fmt-check clippy check snapshot install uninstall clean

help: ## Show this help
	@grep -hE '^[a-zA-Z_-]+:.*## ' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*## "}; {printf "  \033[36m%-10s\033[0m %s\n", $$1, $$2}'

build: ## Build the optimised release binary
	$(CARGO) build --release

debug: ## Build the dev profile (also optimised, with debug info)
	$(CARGO) build

run: build ## Play (pass options with ARGS="...")
	./$(BIN) $(ARGS)

run-new: build ## Play in a freshly generated city
	./$(BIN) --new $(ARGS)

run-window: build ## Play in a 3D accelerated window
	./$(BIN) --window $(ARGS)

windows: ## Build dist/winter-city.exe (works from Linux and WSL)
	./tools/build_windows.sh

run-windows: windows ## From WSL: build and play the Windows version
	./dist/winter-city.exe $(ARGS)

test: ## Run all unit tests
	$(CARGO) test

fmt: ## Format the code
	$(CARGO) fmt

fmt-check: ## Fail if the code is not formatted
	$(CARGO) fmt --check

clippy: ## Lint, treating warnings as errors
	$(CARGO) clippy --all-targets -- -D warnings
	$(CARGO) clippy --all-targets --no-default-features -- -D warnings

check: fmt-check clippy test ## Everything that must pass before a commit

snapshot: build ## Render test scenes to snapshots/*.png for visual review
	rm -rf $(SNAP_DIR)
	./$(BIN) --map $(SNAP_DIR)/world.txt --seed $(SNAP_SEED) --snapshot $(SNAP_DIR)
	python3 tools/ppm2png.py $(SNAP_DIR)
	python3 tools/cells2png.py $(SNAP_DIR)

snapshot-gpu: build ## Render the same scenes with the graphics card
	rm -rf $(SNAP_DIR)/gpu
	./$(BIN) --window --map $(SNAP_DIR)/gpu/world.txt --seed $(SNAP_SEED) --snapshot $(SNAP_DIR)/gpu
	python3 tools/ppm2png.py $(SNAP_DIR)/gpu 1

install: build ## Install the binary to $(PREFIX)/bin
	install -Dm755 $(BIN) $(PREFIX)/bin/winter-city

uninstall: ## Remove the installed binary
	rm -f $(PREFIX)/bin/winter-city

clean: ## Remove build output and snapshots
	$(CARGO) clean
	rm -rf $(SNAP_DIR)
