#!/bin/sh
# Builds and tests announce on its minimum Rust versions, in a scratch copy:
#   1.57   announce, announce-core (with `announce::format`), announce-macros and
#          announce-std; announce without its default feature `proc-macro-api`. Not
#          the tests (announce-tests, renamed): their definers use `repeater`s
#   1.59   the whole workspace, without the UI tests: `tests/ui_*.rs` are emptied in
#          the copy, as they assert the texts of a current rustc
#   1.78   announce and announce-core, and the texts of a failing
#          `Entry::same_context_check`, made by a proc macro of a small crate in the scratch:
#          1.78 has `#[diagnostic::on_unimplemented]` and not yet `do_not_recommend` (1.85).
#          The other steps here have neither, and stable and nightly have both. The check that
#          passes is built on 1.59 (the repeater needs it) and on 1.78
#   1.57   also a small proc-macro crate of that workspace (`texts-pm`) that announces a `pub`
#          item: rustc forbids `#[macro_export]` in a proc-macro crate, so the trampoline is
#          `pub(crate)` there (`cfg(proc_macro)`). It is built, and its test binary run, on 1.57,
#          1.59 and 1.78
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

# The doctests only see that a failing check fails. On 1.78 it must also say why
# (`on_unimplemented`) and must not trip over `do_not_recommend`, which 1.78 does not know. A
# proc macro of a small workspace makes the checks (`Entry::same_context_check`): `texts-pass`
# has a call that passes (in the module of the item, and in a function body of it), and builds
# on 1.59 (the repeater) and on 1.78; `texts-fail` a call that fails.
mkdir texts texts/macros texts/pass texts/fail texts/pm
mkdir texts/macros/src texts/pass/src texts/fail/src texts/pm/src
# The workspace's lock file, so that the crates get the same versions (unicode-width).
cp Cargo.lock texts/Cargo.lock
cat >texts/Cargo.toml <<'MANIFEST'
[workspace]
members = ["macros", "pass", "fail", "pm"]
resolver = "2"
MANIFEST
cat >texts/macros/Cargo.toml <<'MANIFEST'
[package]
name = "texts-macros"
version = "0.0.0"
edition = "2021"

[lib]
proc-macro = true

[dependencies]
announce = { path = "../.." }
proc-macro2 = "1"
MANIFEST
cat >texts/macros/src/lib.rs <<'SOURCE'
use proc_macro::TokenStream;

/// The callback of a chain: the check of the module for the errors of each item, and no item.
#[proc_macro]
pub fn same_context(input: TokenStream) -> TokenStream {
    announce::format::callback(input.into(), |input| {
        let mut out = proc_macro2::TokenStream::new();
        for entry in input.entries_in_order() {
            let mut item = entry.item_without_owned_attrs()?;
            if let Some(table) = entry.type_leak()? {
                if let Err(errors) = table.resolve(&mut item) {
                    out.extend(entry.same_context_check(&errors)?);
                }
            }
        }
        Ok(out)
    })
    .into()
}
SOURCE
# A proc-macro crate that announces a `pub` item in a private module and calls its trampoline.
# It builds twice, as a proc-macro and as the test binary of `cargo test`: `cfg(proc_macro)` is
# set in the first only.
cat >texts/pm/Cargo.toml <<'MANIFEST'
[package]
name = "texts-pm"
version = "0.0.0"
edition = "2021"

[lib]
proc-macro = true

[dependencies]
announce = { path = "../.." }
MANIFEST
cat >texts/pm/src/lib.rs <<'SOURCE'
use proc_macro::TokenStream;

macro_rules! capture {
    (@announce_format "1" [$($l:tt)*] $($k:ident)::+ ! => [$($m:tt)*] { $($item:tt)* } $name:ident) => {
        const $name: &str = stringify!($($item)*);
    };
}

#[allow(dead_code)]
mod model {
    #[announce::announce]
    pub struct Config {
        pub name: u8,
    }
}

model::Config! { [model::Config!, capture!] CONFIG }

#[proc_macro]
pub fn config(_: TokenStream) -> TokenStream {
    format!("{:?}", CONFIG).parse().unwrap()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_item_is_announced() {
        assert!(super::CONFIG.contains("struct Config"));
    }
}
SOURCE
for name in pass fail; do
    cat >texts/$name/Cargo.toml <<MANIFEST
[package]
name = "texts-$name"
version = "0.0.0"
edition = "2021"

[dependencies]
announce = { path = "../.." }
texts-macros = { path = "../macros" }
MANIFEST
done
cat >texts/pass/src/lib.rs <<'SOURCE'
announce::define_repeater!(crate::__repeater);

pub mod m {
    pub trait Base {}

    // A relative trait path in a bound is an error of type-leak in the table of the item.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct Item<T: Base>(pub T);

    // In the module of the item, and in a function body of it: fine.
    Item! { [Item!, texts_macros::same_context!] }

    pub fn in_fn() {
        Item! { [Item!, texts_macros::same_context!] }
    }
}
SOURCE
cat >texts/fail/src/lib.rs <<'SOURCE'
announce::define_repeater!(crate::__repeater);

mod m {
    pub trait Base {}

    #[announce::announce(repeater = crate::__repeater)]
    pub struct Item<T: Base>(pub T);

    // In the module of the item: fine.
    Item! { [Item!, texts_macros::same_context!] }
}

m::Item! { [m::Item!, texts_macros::same_context!] }
SOURCE
for toolchain in 1.57.0 1.59.0 1.78.0; do
    echo "msrv: cargo +$toolchain build and test (a proc-macro crate with a pub item)"
    cargo "+$toolchain" build --offline --manifest-path texts/Cargo.toml -p texts-pm --target-dir target
    cargo "+$toolchain" test --offline --manifest-path texts/Cargo.toml -p texts-pm --target-dir target
done
for toolchain in 1.59.0 1.78.0; do
    echo "msrv: cargo +$toolchain build (a passing check)"
    cargo "+$toolchain" build --offline --manifest-path texts/Cargo.toml -p texts-pass --target-dir target
done
echo "msrv: cargo +1.78.0 build (a failing check)"
if cargo +1.78.0 build --offline --manifest-path texts/Cargo.toml -p texts-fail --target-dir target 2>texts/stderr; then
    echo "msrv: the failing check built" >&2
    exit 1
fi
grep -q "use absolute path: 'Base'" texts/stderr || { cat texts/stderr; echo "msrv: no texts on 1.78" >&2; exit 1; }
grep -q "relative path: resolves only in the module of" texts/stderr || { cat texts/stderr; echo "msrv: no label on 1.78" >&2; exit 1; }
grep -q "is used outside its module" texts/stderr || { cat texts/stderr; echo "msrv: no way in on 1.78" >&2; exit 1; }
! grep -q "^warning" texts/stderr || { cat texts/stderr; echo "msrv: a warning on 1.78" >&2; exit 1; }
# One error: the call in the module passed.
grep -q "due to 1 previous error" texts/stderr || { cat texts/stderr; echo "msrv: not one error on 1.78" >&2; exit 1; }
echo "msrv: ok"
