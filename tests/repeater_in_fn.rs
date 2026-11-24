//! Items with a `repeater` in a function body (`defs::repeater_in_fn`). The impls of the table are
//! `non_local_definitions` there (the trait of the repeater is not the body's), so they allow the
//! lint. The module of the definer denies it and every warning, and the package builds the
//! definer before a test, so an impl that warns fails the build. The copies of the items are made
//! in the body too, where the trampolines of its items are. Here the rows that the body made.

use announce_tests::defs::repeater_in_fn::body;

#[test]
fn the_items_of_a_body_are_announced_with_a_table() {
    let rows = body();
    let found: Vec<(&str, &str)> = rows.iter().map(|r| (r.0, r.2)).collect();
    assert_eq!(
        found,
        [
            ("Open", "struct Open"),
            ("Closed", "struct Closed"),
            ("Tr", "trait Tr (2 items)"),
        ]
    );
    for row in rows {
        let meta: String = row.1.split_whitespace().collect();
        assert!(
            meta.contains("type_leak(repeater=$crate::repeater_in_fn::__in_fn_repeater"),
            "{}",
            meta
        );
    }
}
