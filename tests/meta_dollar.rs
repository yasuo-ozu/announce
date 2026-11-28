//! `$` in the META of a trampoline. The META is part of the generated `macro_rules!`, so it is
//! escaped like the item, and the arm that emits it un-escapes it. A `$name` of the META must
//! come out as written, also where the arms bind that name themselves (`$r`, `$np`), and
//! `crate::` in it is still `$crate::`.
//!
//! The two sources of a `$`: a `meta = ..` entry of the author, and an error of type-leak in the
//! `type_leak(..)` element of an item with a `repeater`. Both layouts.

use announce_tests::defs::meta_dollar as d;
use announce_tests::derive::{rest_probe, table_errors};

fn norm(s: &str) -> String {
    s.split_whitespace().collect()
}

const PATTERN: &str = "my_lib::pattern($r:expr,$np:tt,$($x:tt)*)";
const KEPT: &str = "$crate::kept($r:expr)";

mod direct {
    use super::{d, rest_probe};
    d::UserDirect! { [d::UserDirect!, rest_probe!] }
}

mod single {
    use super::{d, rest_probe};
    d::UserSingle! { [d::UserSingle!, rest_probe!] }
}

mod both {
    use super::{d, rest_probe};
    d::UserSingle! { [d::UserSingle!, d::UserDirect!, rest_probe!] }
}

// The derive route: the derive macros of the tests redirect to the two trampolines, which are
// called with `@__announce_self { .. } @__announce_dollar { $ }` before the list.
mod derive_route {
    use super::{d, rest_probe};
    d::ErrorDirect! {
        [
            d::ErrorDirect!,
            #[derive(announce_tests::derive::MetaDollarDirect)] AsDirect,
            #[derive(announce_tests::derive::MetaDollarSingle)] AsSingle,
            rest_probe!
        ]
    }
}

#[test]
fn a_meta_entry_with_dollar_comes_out_as_written() {
    let want = format!("{},{}", PATTERN, KEPT);
    assert_eq!(direct::META.len(), 1);
    assert_eq!(norm(direct::META[0]), want);
    assert_eq!(single::META.len(), 1);
    assert_eq!(norm(single::META[0]), want);
    // Entries of both layouts in one chain, in the order of the list.
    let both: Vec<String> = both::META.iter().map(|m| norm(m)).collect();
    assert_eq!(both, [want.clone(), want.clone()]);
    // And as a continuation of the derive route: the first entry is the error item.
    let derived: Vec<String> = derive_route::META.iter().map(|m| norm(m)).collect();
    assert_eq!(derived.len(), 3);
    assert!(derived[0].contains("(len!($($x)*))"), "{}", derived[0]);
    assert_eq!(derived[1..], [want.clone(), want]);
}

mod error_direct {
    use super::{d, rest_probe};
    d::ErrorDirect! { [d::ErrorDirect!, rest_probe!] }
}

mod error_single {
    use super::{d, rest_probe};
    d::ErrorSingle! { [d::ErrorSingle!, rest_probe!] }
}

mod error_rows {
    use super::{d, table_errors};
    d::ErrorDirect! { [d::ErrorDirect!, d::ErrorSingle!, table_errors!] ROWS }
}

/// The `type_leak(..)` element of a META that a callback recorded, read back.
fn table_of(meta: &str) -> announce::format::TypeLeak {
    syn::parse_str(&meta.replace("$crate", "crate")).unwrap_or_else(|e| panic!("{}: {}", e, meta))
}

#[test]
fn an_error_of_type_leak_with_dollar_comes_out_as_written() {
    for meta in [error_direct::META[0], error_single::META[0]] {
        // The `$` is in the serialized error (the macro call of the array length, with its
        // arguments), where it is not a variable of the trampoline.
        let text = norm(meta);
        assert!(text.contains("(len!($($x)*))"), "{}", text);
        assert!(
            text.starts_with("type_leak(repeater=$crate::meta_dollar::__meta_dollar_repeater,id=")
        );
        // The table reads back, with the error and the entry (`Local`) next to it.
        let table = table_of(meta);
        let errors = table.referrer.errors();
        assert_eq!(errors.len(), 1, "{}", text);
        assert_eq!(norm(&errors[0].syntax.to_string()), "len!", "{}", text);
        assert_eq!(table.referrer.iter().count(), 1, "{}", text);
    }
    // What a consumer reads is the same in both layouts.
    assert_eq!(error_rows::ROWS, ["len!/error/ok", "len!/error/ok"]);
}
