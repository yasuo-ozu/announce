#!/bin/sh
# Builds and tests announce on its minimum Rust versions, in a scratch copy:
#   1.57   announce, announce-core (with `announce::helper`), announce-macros and
#          announce-std; announce without its default feature `proc-macro-api`. Not
#          the tests (announce-tests, renamed): their definers use `repeater`s
#   1.59   the whole workspace, without the UI tests: `tests/ui_*.rs` are emptied in
#          the copy, as they assert the texts of a current rustc
#   1.78   announce and announce-core: 1.78 is the first with `#[diagnostic::on_unimplemented]`,
#          which the `Announce` trait uses for its error text (1.57 and 1.59 do not have it)
# Needs the rustup toolchains 1.57.0, 1.59.0 and 1.78.0 (`rustup toolchain install
# 1.57.0 --profile minimal`), and a stable cargo of 1.84 or newer. Set
# CARGO_NET_OFFLINE=true to use only the local cargo cache.
#
# Why a copy: cargo 1.57 cannot read a lock file of the current format, nor the
# current registry cache. The copy gets a lock file that the MSRV-aware resolver
# of a recent cargo makes (`fallback`), and its sources vendored. (`unicode-width`
# declares no `rust-version`, so that resolver cannot know that 0.1.14 needs rustc
# 1.66: announce-core caps it below 0.1.13 itself.)
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
echo "msrv: working in $work"

(cd "$root" && tar cf - --exclude=target --exclude=.git --exclude=bench --exclude=Cargo.lock .) |
    (cd "$work" && tar xf -)
cd "$work"

CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo +stable generate-lockfile
mkdir -p .cargo
# What `cargo vendor` prints is the source replacement for crates.io.
cargo +stable vendor vendor >.cargo/config.toml

run() {
    echo "msrv: cargo +$*"
    cargo "+$@" --offline
}

run 1.57.0 test -p announce -p announce-core -p announce-macros -p announce-std
run 1.57.0 build -p announce-std --no-default-features
run 1.57.0 build -p announce --no-default-features
for f in tests/ui_*.rs; do
    : >"$f"
done
run 1.59.0 test --workspace
run 1.78.0 test -p announce -p announce-core

echo "msrv: ok"
