//! The copy of an item with a `repeater` that `Entry::item_resolved` makes has plain trait
//! projections (`defs::plain_copy`), so a generic copy takes the built-in derives. The copies
//! below are generic and derive `Debug`, `PartialEq` and `Clone`, and are made in another crate
//! than the one that defines the items.

use announce_tests::defs::plain_copy::m::inner::{Local, Slice, Wrap};

mod copy {
    announce_tests::defs::plain_copy::m::Holder! {
        [announce_tests::defs::plain_copy::m::Holder!, announce_tests::derive::derived_copy!] HolderCopy
    }
    announce_tests::defs::plain_copy::m::Either! {
        [announce_tests::defs::plain_copy::m::Either!, announce_tests::derive::derived_copy!] EitherCopy
    }
}

use copy::{EitherCopy, HolderCopy};

fn holder<'a, T: Clone + 'a, const B: bool>(data: &'a [T], value: T) -> HolderCopy<'a, T, B> {
    HolderCopy {
        wrapped: Wrap(value.clone()),
        many: vec![Wrap(value)],
        slice: Slice(data),
        local: Local(3),
    }
}

#[test]
fn a_generic_copy_takes_the_built_in_derives() {
    let data = [1u8, 2];
    let a = holder::<u8, true>(&data, 9);
    // The fields have the types of the item: the projections of the repeater are those types.
    let _: &Wrap<u8, true> = &a.wrapped;
    let _: &Vec<Wrap<u8, true>> = &a.many;
    let _: &Slice<u8> = &a.slice;
    let _: &Local = &a.local;
    // `Clone`, `PartialEq` and `Debug` are the derived impls, for each `T` and `B`.
    let b = a.clone();
    assert_eq!(a, b);
    let c = HolderCopy::<u8, true> {
        local: Local(4),
        ..b.clone()
    };
    assert_ne!(a, c);
    assert_eq!(
        format!("{:?}", a),
        "HolderCopy { wrapped: Wrap(9), many: [Wrap(9)], slice: Slice([1, 2]), local: Local(3) }"
    );
    let off = holder::<&str, false>(&["x"], "y");
    let _: &Wrap<&str, false> = &off.wrapped;
    assert_eq!(off.clone(), off);
    assert_eq!(
        format!("{:?}", off),
        "HolderCopy { wrapped: Wrap(\"y\"), many: [Wrap(\"y\")], slice: Slice([\"x\"]), local: Local(3) }"
    );
}

#[test]
fn a_generic_enum_copy_takes_the_built_in_derives() {
    let left = EitherCopy::<u8, false>::Left(Wrap(1));
    let right = EitherCopy::<u8, false>::Right { local: Local(2) };
    assert_eq!(left.clone(), left);
    assert_ne!(left, right);
    assert_eq!(format!("{:?}", left), "Left(Wrap(1))");
    assert_eq!(format!("{:?}", right), "Right { local: Local(2) }");
}
