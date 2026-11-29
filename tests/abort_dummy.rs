//! A check and a transformer that report with proc-macro-error, and are built on
//! `checker_with_dummy` and `transformer_with_dummy` with `proc_macro_error::set_dummy`
//! (`abort_no_tuple` and `abort_no_generics` of `announce_test_derive`), when they report nothing:
//! `#[proc_macro_error]` returns what the function returned, so they behave as the plain ones.
//! The cases where they abort are UI tests: `check_abort_keeps_the_item` in
//! `tests/ui_checks.rs`, and `transformer_abort_still_calls_the_callback` in
//! `tests/ui_trampoline.rs`.

use announce_tests::derive::{abort_no_generics, summary};

#[announce::announce(announce_tests::derive::abort_no_tuple(fine))]
pub struct Named {
    pub a: u8,
}

#[announce::announce(announce_tests::derive::abort_no_tuple(fine))]
pub struct Generic<T> {
    pub t: T,
}

mod checked {
    use super::summary;
    super::Named! { [super::Named!, summary!] ROWS }
}

mod transformed {
    use super::{abort_no_generics, summary};
    super::Named! { [super::Named!, abort_no_generics!, summary!] ROWS }
}

#[test]
fn a_check_that_aborts_nothing_lets_the_item_and_its_trampoline_through() {
    let _ = (Named { a: 1 }, Generic { t: 1u8 });
    // The trampoline of the item reached the callback, with the check in its META.
    let [(key, meta, item)] = <[_; 1]>::try_from(checked::ROWS).unwrap();
    assert_eq!((key, item), ("Named", "struct Named"));
    assert!(
        meta.contains("abort_no_tuple") && meta.contains("fine"),
        "{}",
        meta
    );
    assert!(!meta.contains("no_generics"), "{}", meta);
}

#[test]
fn a_transformer_that_aborts_nothing_rewrites_the_entry_and_forwards_it() {
    let [(key, meta, item)] = <[_; 1]>::try_from(transformed::ROWS).unwrap();
    assert_eq!((key, item), ("Named", "struct Named"));
    // `no_generics` is what the transformer added to the META: the callback got the rewritten
    // entry, not the dummy.
    assert!(meta.ends_with("no_generics"), "{}", meta);
}
