# Thin wrapper over cargo and scripts/install.sh (unix; on Windows use the
# release zip or scripts/package.ps1).

PREFIX ?= $(HOME)/.local

.PHONY: build test install

build:
	cargo build --release

test:
	cargo test

# Builds a release binary and installs agents-bridge into $(PREFIX)/bin.
install:
	sh scripts/install.sh --prefix "$(PREFIX)"
