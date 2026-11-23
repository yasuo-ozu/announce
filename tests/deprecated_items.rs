//! `#[deprecated]` items that are announced (`defs::deprecated_items`). The code that
//! `#[announce]` generates names the item, and a crate that denies `deprecated` (or all warnings)
//! must still build. That is checked where the items are defined: the module denies `deprecated`
//! and `single_use_lifetimes`, and every subcrate of the package is built before a test. Here the
//! trampolines and the `Announce` impls are used from another crate.

use announce_tests::defs::announce::Announce;
use announce_tests::defs::deprecated_items as d;
use announce_tests::derive::{leak_types, summary};

fn is_announce<T: ?Sized + Announce>() {}

#[test]
#[allow(deprecated)]
fn the_announce_impls_are_there() {
    is_announce::<d::Generic<'static, u8>>();
    is_announce::<d::Choice>();
    is_announce::<d::Raw>();
    is_announce::<dyn d::Simple>();
    is_announce::<d::Table<'static, u8>>();
    is_announce::<d::PubSelf>();
}

mod all {
    use super::{d, summary};
    d::Generic! {
        [
            d::Generic!, d::Choice!, d::Raw!, d::Simple!, d::Table!, d::PubSelf!, d::WithSelf!,
            d::mocked::Stand!, d::NotEmitted!, summary!
        ] ALL
    }
}

#[test]
fn the_trampolines_are_called_from_another_crate() {
    let items: Vec<&str> = all::ALL.iter().map(|r| r.2).collect();
    assert_eq!(
        items,
        [
            "struct Generic",
            "enum Choice",
            "union Raw",
            "trait Simple (1 items)",
            "struct Table",
            "struct PubSelf",
            "trait WithSelf (2 items)",
            "trait Stand (1 items)",
            "struct NotEmitted",
        ]
    );
}

mod tables {
    use super::{d, leak_types};
    d::Table! { [d::Table!, d::PubSelf!, d::WithSelf!, leak_types!] T }
}

#[test]
fn the_tables_have_their_entries() {
    // An entry for each of them: `Local`, and `Wrap<Self>` where the item names `Self`.
    let rows: Vec<usize> = tables::T.iter().map(|r| r.matches('@').count()).collect();
    assert_eq!(rows, [1, 2, 2], "{:?}", tables::T);
}
