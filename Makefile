NSH ?= $(shell command -v nsh 2>/dev/null || echo "$(HOME)/.local/bin/nsh")
JOBS ?= 2
PACKAGE_DIR ?= package
DEV_PORT ?= 8790
CARGO_MANIFEST := ext/echo-native/Cargo.toml
SHERPA_ONNX_LIB_DIR ?= $(shell find third_party/sherpa-onnx -maxdepth 2 -type d -name lib 2>/dev/null | head -n 1 | xargs -I{} python3 -c 'import os,sys; print(os.path.abspath(sys.argv[1]))' {} 2>/dev/null)
BUILD_ENV := PATH="$(HOME)/.cargo/bin:$$PATH" CARGO_BUILD_JOBS=$(JOBS) RAYON_NUM_THREADS=$(JOBS)$(if $(SHERPA_ONNX_LIB_DIR), SHERPA_ONNX_LIB_DIR="$(SHERPA_ONNX_LIB_DIR)")

.DEFAULT_GOAL := help
.PHONY: help dev dev-app check test test-rust test-ui build package-macos package-linux package-windows download-asr-libs download-asr-models clean

help:
	@echo "Echo build targets (default concurrency JOBS=$(JOBS)):"
	@echo "  make dev                  Run Echo desktop app via NSH"
	@echo "  make dev-app              Run macOS hot-reload dev inside EchoDev.app (mic TCC prompt)"
	@echo "  make check                Type-check TSX and check Rust native module"
	@echo "  make test-rust            Run Rust native unit & integration tests"
	@echo "  make test-ui              Run NSH UI tests in an isolated temp data dir"
	@echo "  make test                 Run both test-rust and test-ui"
	@echo "  make build                Build Echo app binaries"
	@echo "  make package-macos        Package macOS .app into $(PACKAGE_DIR)/macos"
	@echo "  make package-linux        Package Linux bundle into $(PACKAGE_DIR)/linux"
	@echo "  make package-windows      Package Windows bundle into $(PACKAGE_DIR)/windows"
	@echo "  make download-asr-libs    Pre-fetch sherpa-onnx static native libs into third_party/sherpa-onnx"
	@echo "  make download-asr-models  Download Silero VAD + SenseVoice INT8 models into user app data dir"
	@echo "  make clean                Remove generated NSH, package, and Rust artifacts"
	@echo ""
	@echo "Override concurrency with e.g. 'make build JOBS=4'."

dev:
	$(BUILD_ENV) $(NSH) run

dev-app:
	$(BUILD_ENV) NSH="$(NSH)" PORT="$(DEV_PORT)" ./scripts/dev-macos-app.sh

check:
	$(BUILD_ENV) $(NSH) check

test-rust:
	$(BUILD_ENV) cargo test --manifest-path $(CARGO_MANIFEST) --lib

test-ui:
	@tmp=$$(mktemp -d); \
	trap 'rm -rf "$$tmp"' EXIT; \
	$(BUILD_ENV) ECHO_DATA_DIR="$$tmp" $(NSH) test

test: test-rust test-ui

build:
	$(BUILD_ENV) $(NSH) build

package-macos:
	mkdir -p $(PACKAGE_DIR)/macos
	$(BUILD_ENV) $(NSH) package --target macos --out $(PACKAGE_DIR)/macos

package-linux:
	mkdir -p $(PACKAGE_DIR)/linux
	$(BUILD_ENV) $(NSH) package --target linux --out $(PACKAGE_DIR)/linux

package-windows:
	mkdir -p $(PACKAGE_DIR)/windows
	$(BUILD_ENV) $(NSH) package --target windows --out $(PACKAGE_DIR)/windows

download-asr-libs:
	./scripts/download_sherpa_onnx_libs.sh

download-asr-models:
	./scripts/download_asr_models.sh

clean:
	rm -rf .nsh src/.nsh $(PACKAGE_DIR) dist build ext/echo-native/target
