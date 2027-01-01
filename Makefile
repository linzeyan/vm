# vm: Linux machines on Windows without an installation. Build, lint and package in WSL or on a Mac, test in WSL or in a machine.
#
#   make setup    install tools and the pre-push hook
#   make test     unit tests, run on Windows
#   make check    everything; run before push or tag

SHELL := /bin/bash

# Where `make dist` puts vm.exe.
WINDOWS ?= /mnt/c/Users/$(USER)/Downloads/vm

VERSION := $(shell sed -n 's/^var version = "\(.*\)"/\1/p' main.go)
QEMU    := $(shell awk '{print $$2}' qemu.sha256)

RUN   := mise exec --
RUST  := x86_64-pc-windows-gnu
GO    := GOOS=windows GOARCH=amd64 CGO_ENABLED=0 $(RUN) go
LINUX := GOOS=linux GOARCH=amd64 CGO_ENABLED=0 $(RUN)

# VM_RELEASES=http://... makes a vm.exe that looks for QEMU and newer versions there instead of on GitHub.
LDFLAGS := -s -w $(if $(VM_RELEASES),-X main.releases=$(VM_RELEASES) -X main.qemuReleases=$(VM_RELEASES))

.DEFAULT_GOAL := help
.PHONY: help setup build gui unit test e2e lint check dist package clean

help: ## Show this help
	@awk 'BEGIN {FS = ":.*?## "}; /^[a-z0-9-]+:.*?## / {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

setup: ## Install tools and the pre-push hook
	mise install
	git config core.hooksPath .githooks

build: build/vm-run ## Build build/vm.exe
	$(GO) build -trimpath -ldflags='$(LDFLAGS)' -o build/vm.exe .

gui: ## Build build/vm-gui.exe, the window
	cd gui && $(RUN) cargo zigbuild --locked --release --target $(RUST)
	mkdir -p build
	cp gui/target/$(RUST)/release/vm-gui.exe build/

build/vm-run: $(wildcard run/*.go run/*.sh interop/*.go) go.mod
	$(LINUX) go build -trimpath -ldflags='-s -w' -o $@ ./run

build/$(QEMU): qemu.sha256
	mkdir -p build
	curl -fL# --retry 3 -o $@.part https://github.com/linzeyan/qemu-msys2/releases/download/linzeyan/vm/$(QEMU:-windows-amd64.zip=)/$(QEMU)
	awk '{print $$1 "  $@.part"}' qemu.sha256 | shasum -a 256 --check
	mv $@.part $@

unit: build/vm-run ## Unit tests of the Linux parts, and build the others as a Windows program, build/unit/vm.test.exe
	$(RUN) go test ./interop $(if $(filter Linux,$(shell uname)),./run)
	$(GO) test -c -o build/unit/vm.test.exe .

test: unit gui ## Unit tests; those of vm.exe and of the real window run on Windows
	cp build/vm-gui.exe build/unit/
	cd gui && $(RUN) cargo test --locked
	./test.sh

e2e: build build/$(QEMU) ## Create, use and delete real machines; needs 5 GB of free Windows memory
	python3 e2e/e2e.py build/vm.exe

lint: build/vm-run ## Formatting and static checks
	@test -z "$$($(RUN) gofmt -l .)" || { $(RUN) gofmt -d .; exit 1; }
	$(GO) vet . ./e2e/handles
	$(LINUX) go vet ./run ./interop ./e2e/speed
	GOOS=windows $(RUN) golangci-lint run --disable errcheck . ./e2e/handles
	$(LINUX) golangci-lint run --disable errcheck ./run ./interop ./e2e/speed
	cd gui && $(RUN) cargo fmt --check
	cd gui && $(RUN) cargo clippy --locked --all-targets --target $(RUST) --target x86_64-unknown-linux-musl -- -D warnings
	@git diff --quiet HEAD && git rev-parse 'HEAD^{tree}' >"$$(git rev-parse --git-path lint-ok)" || true

check: lint test e2e ## Everything

# Windows lets a running program be renamed but not overwritten. vm.exe removes the old one later.
dist: build gui build/$(QEMU) ## Put vm.exe, vm-gui.exe and QEMU in the Windows Downloads folder, also while a machine is on
	mkdir -p "$(WINDOWS)"
	cp build/$(QEMU) "$(WINDOWS)/"
	for f in vm-gui.exe vm.exe; do \
		cp "build/$$f" "$(WINDOWS)/$$f.0.new" && \
		{ [ ! -e "$(WINDOWS)/$$f" ] || mv "$(WINDOWS)/$$f" "$(WINDOWS)/$$f.$$(date +%s).old"; } && \
		mv "$(WINDOWS)/$$f.0.new" "$(WINDOWS)/$$f" || exit; \
	done

MODULE := {{with .Module}}{{if not .Main}}{{.Path}} {{.Version}} {{.Dir}}{{end}}{{end}}

package: build gui ## Put the files of a vm release in build/package
	mkdir -p build/package
	rm -f build/package/*
	set -eo pipefail; { echo "vm.exe contains these parts by others. Go:"; echo; cat "$$($(RUN) go env GOROOT)/LICENSE"; \
		{ $(GO) list -deps -f '$(MODULE)' .; $(LINUX) go list -deps -f '$(MODULE)' ./run; } | sort -u | \
		while read -r module version dir; do printf '\n\n%s %s:\n\n' "$$module" "$$version"; cat "$$dir/LICENSE"; done; \
		cd gui && $(RUN) ./licenses.py $(RUST); } >build/licenses.txt
	zip -9 -j -X build/package/vm-$(VERSION)-windows-amd64.zip build/vm.exe build/vm-gui.exe LICENSE build/licenses.txt
	(echo $(VERSION); cd build && shasum -a 256 vm.exe vm-gui.exe) >build/package/latest.txt
	cat build/package/latest.txt

clean: ## Remove build output
	rm -rf build gui/target
