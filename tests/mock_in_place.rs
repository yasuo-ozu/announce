//! A mock is compiled in place, in a `const _` block (`defs::mock_in_place`): the names in it
//! resolve as at the item, so `super::`, the items of a `#[no_implicit_prelude]` module and the
//! local items of a function body work; it is not emitted, and it is announced. The definer
//! denies the warnings that the copy could cause, and every subcrate of the package is built
//! before a test, so a copy that warns fails the build. Here the trampolines are called.

use announce_tests::defs::mock_in_place as d;
use announce_tests::derive::summary;

type Rows = &'static [(&'static str, &'static str, &'static str)];

/// What the mocks stand in for.
const OPTION: &str = "::core::option::Option";
const ITERATOR: &str = "::core::iter::Iterator";

mod rows_nested {
    use super::{d, summary};
    d::nested::Struct! {
        [d::nested::Struct!, d::nested::Enum!, d::nested::Union!, d::nested::Trait!,
         d::nested::Alias!, d::nested::inline!, d::nested::lower_case!, d::no_self::Generic!, d::no_self::Trait!,
         summary!] ALL
    }
}

mod rows_bare {
    use super::{d, summary};
    d::bare::Struct! {
        [d::bare::Struct!, d::bare::Enum!, d::bare::Union!, d::bare::Trait!, d::bare::Alias!,
         d::bare::inline!, summary!] ALL
    }
}

/// The row of the trampoline `key`: its META without spaces, and what it carries.
fn row(rows: Rows, key: &str, kind: &str, nth: usize) -> String {
    let found: Vec<_> = rows.iter().filter(|r| r.0 == key).collect();
    let row = found
        .get(nth)
        .unwrap_or_else(|| panic!("{} is not in {:?}", key, rows));
    assert_eq!(row.2, kind, "{}", key);
    row.1.split_whitespace().collect()
}

/// Every mock is announced, with `mock(..)` in its META, and with the table of its `repeater`
/// where it has one.
fn announced(rows: Rows, key: &str, kind: &str, mock: &str, table: bool) {
    let meta = row(rows, key, kind, 0);
    assert!(
        meta.contains(&format!("mock({})", mock)),
        "{}: {}",
        key,
        meta
    );
    assert_eq!(meta.contains("type_leak("), table, "{}: {}", key, meta);
}

#[test]
fn the_mocks_of_a_nested_module_are_announced() {
    let rows = rows_nested::ALL;
    announced(rows, "Struct", "struct Struct", OPTION, true);
    announced(rows, "Enum", "enum Enum", OPTION, true);
    announced(rows, "Union", "union Union", OPTION, true);
    announced(rows, "Trait", "trait Trait (2 items)", ITERATOR, true);
    announced(rows, "Alias", "type Alias", OPTION, false);
    announced(rows, "inline", "mod inline", "::core::option", false);
    announced(
        rows,
        "lower_case",
        "struct lower_case",
        "::core::primitive::u8",
        false,
    );
}

#[test]
fn the_mocks_of_a_no_implicit_prelude_module_are_announced() {
    let rows = rows_bare::ALL;
    announced(rows, "Struct", "struct Struct", OPTION, true);
    announced(rows, "Enum", "enum Enum", OPTION, true);
    announced(rows, "Union", "union Union", OPTION, true);
    announced(rows, "Trait", "trait Trait (1 items)", ITERATOR, true);
    announced(rows, "Alias", "type Alias", OPTION, false);
    announced(rows, "inline", "mod inline", "::core::option", false);
}

#[test]
fn the_mocks_of_a_function_body_are_announced() {
    let rows = d::in_a_fn();
    announced(rows, "Struct", "struct Struct", OPTION, true);
    announced(rows, "Trait", "trait Trait (1 items)", ITERATOR, true);
    announced(rows, "Alias", "type Alias", OPTION, false);
    announced(rows, "inline", "mod inline", "::core::option", false);
}

#[test]
fn a_mock_that_needs_no_self_is_announced_with_its_table() {
    let rows = rows_nested::ALL;
    announced(rows, "Generic", "struct Generic", OPTION, true);
    // The same name as the mock of `nested`, in another module.
    let meta = row(rows, "Trait", "trait Trait (3 items)", 1);
    assert!(meta.contains("type_leak("), "{}", meta);
}
