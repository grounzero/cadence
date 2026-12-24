# SPDX-License-Identifier: GPL-3.0-or-later
#
# The build that OpenBench's workers run. Cargo is the build system: a worker runs `make -j
# EXE=<name>` and expects the binary at `./<name>`, but Cargo puts it under target/, so this file
# runs Cargo and copies the result.
#
# There is deliberately no RUSTFLAGS and no `-C target-cpu=native`. A binary whose code depends on
# the machine that built it could count different bench nodes on different workers, and OpenBench
# checks that they all agree.
#
# So every worker builds the same portable binary with the release profile in Cargo.toml. Code for
# one kind of processor must be chosen by the engine as it runs, where it can be tested.
#
# `cargo` must be on the worker's PATH, because the recipe below runs it. The server gives Cadence's
# work only to a worker that reported a `cargo` at least as new as
# openbench/overlay/Engines/Cadence.json asks for.

EXE ?= cadence

# 1 lists the search's constants as UCI options, which only a tune's own commit sets and main never
# does. The environment cannot change this assignment, so only that commit or `make TUNE=1` can.
TUNE := 0
ifeq ($(TUNE),1)
    FEATURES := --features tune
else
    FEATURES :=
endif

# A RUSTFLAGS from the environment would replace the flags for each target in .cargo/config.toml,
# and a target's own CARGO_TARGET_<triple>_RUSTFLAGS would add to them. None of these may reach
# Cargo.
unexport RUSTFLAGS CARGO_ENCODED_RUSTFLAGS $(filter CARGO_TARGET_%_RUSTFLAGS,$(.VARIABLES))

ifeq ($(OS),Windows_NT)
    EXT := .exe
else
    EXT :=
endif

.PHONY: all clean

all:
	cargo build --locked --release -p cadence-engine $(FEATURES)
	cp target/release/cadence$(EXT) $(EXE)$(EXT)

clean:
	cargo clean
	rm -f $(EXE)$(EXT)
