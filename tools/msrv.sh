#!/bin/sh
# Builds and tests announce on its minimum Rust versions, in a scratch copy:
#   1.57   announce, announce-core (with `announce::format`), announce-macros and
#          announce-std; announce without its default feature `proc-macro-api`. Not
#          the tests (announce-tests, renamed): their definers use `repeater`s
#   1.59   the whole workspace, without the UI tests: `tests/ui_*.rs` are emptied in
#          the copy, as they assert the texts of a current rustc
#   1.78   announce and announce-core, and the texts of a failing `announce::same_context!`:
#          1.78 has `#[diagnostic::on_unimplemented]` and not yet `do_not_recommend` (1.85).
#          The other steps here have neither, and stable and nightly have both
# Needs the rustup toolchains 1.57.0, 1.59.0 and 1.78.0 (`rustup toolchain install
# 1.57.0 --profile minimal`), and a stable cargo of 1.84 or newer. Set
# CARGO_NET_OFFLINE=true to use only the local cargo cache.
#
# Why a copy: cargo 1.57 cannot read a lock file of the current format, nor the
# current registry cache. The copy gets a lock file that the MSRV-aware resolver
# of a recent cargo makes (`fallback`), and its sources vendored. (`unicode-width`
# declares no `rust-version`, so that resolver cannot know that 0.1.14 needs rustc
# 1.66: announce-core caps it below 0.1.13 itself.)
#
# `type-leak` is a path dependency outside the repository (`../type-leak`, see
# the root Cargo.toml). The scratch directory therefore has the same layout as
# the checkout: `$scratch/ozu` is the copy of the repository and
# `$scratch/type-leak` the copy of the checkout, so the relative paths in the
# manifests (`../type-leak`, `../../type-leak`) still resolve. `cargo vendor`
# leaves path dependencies where they are and vendors their dependencies. Set
# TYPE_LEAK_DIR to use another checkout of type-leak than `../type-leak`.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
type_leak=$(cd "${TYPE_LEAK_DIR:-$root/../type-leak}" && pwd)
scratch=$(mktemp -d)
work=$scratch/ozu
trap 'rm -rf "$scratch"' EXIT
echo "msrv: working in $work (type-leak from $type_leak)"

mkdir "$work" "$scratch/type-leak"
(cd "$root" && tar cf - --exclude=target --exclude=.git --exclude=bench --exclude=Cargo.lock .) |
    (cd "$work" && tar xf -)
(cd "$type_leak" && tar cf - --exclude=target --exclude=.git --exclude=Cargo.lock .) |
    (cd "$scratch/type-leak" && tar xf -)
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

# The doctests only see that a failing `same_context!` fails. On 1.78 it must also say why
# (`on_unimplemented`) and must not trip over `do_not_recommend`, which 1.78 does not know.
mkdir texts
# The workspace's lock file, so that the crate gets the same versions (unicode-width).
cp Cargo.lock texts/Cargo.lock
cat >texts/Cargo.toml <<'MANIFEST'
[package]
name = "texts"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
announce = { path = ".." }
MANIFEST
mkdir texts/src
cat >texts/src/lib.rs <<'SOURCE'
announce::define_repeater!(crate::__repeater);

mod m {
    pub trait Base {}

    // A relative trait path in a bound is an error of type-leak in the table of the item.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct Item<T: Base>(pub T);

    // In the module of the item: fine.
    Item! { [Item!, announce::same_context!] }
}

m::Item! { [m::Item!, announce::same_context!] }
SOURCE
echo "msrv: cargo +1.78.0 build (a failing same_context!)"
if cargo +1.78.0 build --offline --manifest-path texts/Cargo.toml --target-dir target 2>texts/stderr; then
    echo "msrv: the failing same_context! built" >&2
    exit 1
fi
grep -q "use absolute path: 'Base'" texts/stderr || { cat texts/stderr; echo "msrv: no texts on 1.78" >&2; exit 1; }
grep -q "is used outside its module" texts/stderr || { cat texts/stderr; echo "msrv: no way in on 1.78" >&2; exit 1; }
! grep -q "^warning" texts/stderr || { cat texts/stderr; echo "msrv: a warning on 1.78" >&2; exit 1; }
# One error: the call in the module passed.
grep -q "due to 1 previous error" texts/stderr || { cat texts/stderr; echo "msrv: not one error on 1.78" >&2; exit 1; }
echo "msrv: ok"
