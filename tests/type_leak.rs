//! Repeater tables as a consumer sees them: the META, and the items re-emitted
//! through `Entry::item_resolved` in modules where the relative types are not in scope.

use announce::format::TypeLeak;

/// The table of a META that a callback recorded, read back (`$crate` is a crate path again).
fn table_of(meta: &str) -> TypeLeak {
    syn::parse_str(&meta.replace("$crate", "crate")).unwrap_or_else(|e| panic!("{}: {}", e, meta))
}

/// How many entries a table has: its errors are ignored in a copy.
fn entries_of(table: &TypeLeak) -> usize {
    table
        .result
        .clone()
        .ignore_if(|_| true)
        .finish()
        .unwrap()
        .iter()
        .count()
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect()
}

/// The META with the random `id = <digits>u64` replaced by `id=ID`.
fn without_id(meta: &str) -> String {
    let m = norm(meta);
    let start = m.find("id=").expect("no id in META") + "id=".len();
    let end = start + m[start..].find("u64").expect("id without u64 suffix") + "u64".len();
    assert!(
        m[start..end - 3].chars().all(|c| c.is_ascii_digit()),
        "{}",
        m
    );
    format!("{}ID{}", &m[..start], &m[end..])
}

// H4: a repeater, but only absolute types: the table is there and empty (no entry, no error).
mod empty {
    pub mod re {
        ::announce_tests::defs::empty_table::NoLeaks! { [::announce_tests::defs::empty_table::NoLeaks!, ::announce_tests::derive::apply_leak!] M }
    }
    pub mod ty {
        ::announce_tests::defs::empty_table::NoLeaks! { [::announce_tests::defs::empty_table::NoLeaks!, ::announce_tests::derive::leak_types!] T }
    }
}

#[test]
fn repeater_with_only_absolute_types_has_an_empty_table() {
    let meta = without_id(empty::re::M[0]);
    assert!(
        meta.starts_with(
            "type_leak(repeater=$crate::empty_table::Repeater,id=ID,context=0,result=["
        ),
        "{}",
        meta
    );
    // No entry and no error.
    let table = table_of(empty::re::M[0]);
    assert_eq!(entries_of(&table), 0);
    assert!(table.result.errors().is_empty());
    // `Entry::type_leak()` is `Some`, with no entry.
    assert_eq!(empty::ty::T, ["[]"]);
    // The item is unchanged.
    let v = empty::re::NoLeaks {
        a: 1,
        b: vec![2],
        c: Some(announce_tests::defs::empty_table::NoLeaks2),
    };
    assert_eq!(v.b, [2]);
}

// M6: bounds and const generics of the item survive in the table and the item.
mod bounds {
    pub mod bounded {
        ::announce_tests::defs::table_bounds::Bounded! { [::announce_tests::defs::table_bounds::Bounded!, ::announce_tests::derive::apply_leak!] M }
    }
    pub mod arr {
        ::announce_tests::defs::table_bounds::ArrOfLocal! { [::announce_tests::defs::table_bounds::ArrOfLocal!, ::announce_tests::derive::apply_leak!] M }
    }
    pub mod konst {
        ::announce_tests::defs::table_bounds::ConstArg! { [::announce_tests::defs::table_bounds::ConstArg!, ::announce_tests::derive::apply_leak!] M }
    }
    pub mod both {
        ::announce_tests::defs::table_bounds::Both! { [::announce_tests::defs::table_bounds::Both!, ::announce_tests::derive::apply_leak!] M }
    }
}

#[test]
fn repeater_table_keeps_bounds() {
    use announce_tests::defs::table_bounds::inner::{Local, Wrap};
    // `T: Clone` is a bound of the item, and `Wrap<T>` needs it to be well-formed.
    let b = bounds::bounded::Bounded::<u8>(vec![1], Wrap(2), Local(3));
    assert_eq!((b.0[0], b.1 .0, b.2), (1, 2, Local(3)));
    // Only the relative types are carried; `::std::vec::Vec<T>` is left as written.
    let m = without_id(bounds::bounded::M[0]);
    assert!(
        m.starts_with("type_leak(repeater=$crate::table_bounds::Repeater,id=ID,context="),
        "{}",
        m
    );
    assert!(m.contains(",result=[\"type-leak-format-"), "{}", m);
    assert!(!m.contains("Vec"), "{}", m);
}

#[test]
fn repeater_table_const_generics() {
    use announce_tests::defs::table_bounds::inner::{Buf, Local, Lt};
    // `[Local; N]`: `Local` is carried, the const parameter stays on the array.
    let a = bounds::arr::ArrOfLocal::<2>([Local(1), Local(2)]);
    assert_eq!(a.0[1], Local(2));
    // `Buf<N>` mentions the const parameter.
    let c = bounds::konst::ConstArg::<3>(Buf([1, 2, 3]));
    assert_eq!(c.0 .0, [1, 2, 3]);
    // Lifetime, type and const parameters in one item.
    let x = 7u8;
    let b = bounds::both::Both::<u8, 2>(
        Lt(&x),
        announce_tests::defs::table_bounds::inner::Wrap(1u8),
        Buf([0, 0]),
    );
    assert_eq!(*b.0 .0, 7);
}

// M7: `allow_std_prelude = true` with a repeater.
mod prelude {
    pub mod re {
        ::announce_tests::defs::prelude_leak::Holder! { [::announce_tests::defs::prelude_leak::Holder!, ::announce_tests::derive::apply_leak!] M }
    }
    pub mod ty {
        ::announce_tests::defs::prelude_leak::Holder! { [::announce_tests::defs::prelude_leak::Holder!, ::announce_tests::derive::leak_types!] T }
    }
}

#[test]
fn allow_std_prelude_with_repeater() {
    use announce_tests::defs::prelude_leak::inner::Local;
    // The item is re-emitted by `apply_leak!` in a module where `Local` is not in
    // scope, and it compiles: that is the point. The prelude names themselves
    // (`Vec`, `Option`, `Box`, `String`) resolve through the caller's prelude;
    // `Local` has to come from the table.
    let h = prelude::re::Holder {
        a: vec![Local(1)],
        b: Some(Box::new(Local(2))),
        s: String::from("s"),
    };
    assert_eq!(h.a[0], Local(1));
    assert_eq!(*h.b.unwrap(), Local(2));
    // The relative `Local` is carried, in whichever types around it type-leak
    // interns (which prelude wrapper that is, is its business). `String` needs
    // nothing and is not carried.
    let row = match prelude::ty::T {
        [row] => row,
        t => panic!("one entry expected: {:?}", t),
    };
    assert!(row.contains("Local"), "{}", row);
    assert!(!row.contains("String"), "{}", row);
    let m = norm(prelude::re::M[0]);
    assert!(m.contains("type_leak(repeater="), "{}", m);
    assert!(m.contains("Local"), "{}", m);
    assert!(!m.contains("String"), "{}", m);
}

// With a `repeater`, the errors of type-leak travel in the table: the consumer reports them, or
// allows them. Without one there is no table: `#[announce]` reports them at the definition.
mod errors {
    pub mod rows {
        ::announce_tests::defs::table_errors::OnlyErrors! {
            [
                ::announce_tests::defs::table_errors::OnlyErrors!,
                ::announce_tests::defs::table_errors::Mixed!,
                ::announce_tests::defs::table_errors::Clean!,
                ::announce_tests::defs::table_errors::Nothing!,
                ::announce_tests::derive::table_errors!
            ] ROWS
        }
    }
    pub mod only {
        ::announce_tests::defs::table_errors::OnlyErrors! {
            [::announce_tests::defs::table_errors::OnlyErrors!, ::announce_tests::derive::leak_types!] T
        }
    }
    pub mod meta {
        ::announce_tests::defs::table_errors::OnlyErrors! {
            [::announce_tests::defs::table_errors::OnlyErrors!, ::announce_tests::defs::table_errors::Mixed!, ::announce_tests::defs::table_errors::Clean!, ::announce_tests::defs::table_errors::Nothing!, ::announce_tests::derive::rest_probe!]
        }
    }
}

#[test]
fn the_errors_of_type_leak_are_in_the_table_for_the_consumer() {
    // Newest first in the chain, oldest first in the rows: `OnlyErrors`, `Mixed`, `Clean`,
    // `Nothing`. The errors are the causes in the definitions, as type-leak found them;
    // `item_resolved` fails with them, and works after the consumer allowed them. A table
    // without errors applies as it is, and `Nothing` has no table.
    assert_eq!(
        errors::rows::ROWS,
        ["Base/error/ok", "Wrap<'_>/error/ok", "/ok/ok", "-"]
    );
}

#[test]
fn a_repeater_table_has_the_errors_and_the_entries() {
    // The META of an item with a `repeater` always has the repeater and the `id`, the context and
    // the result: with the error only (`OnlyErrors`), with the entry and the error (`Mixed`) and
    // with the entry alone (`Clean`).
    let m = errors::meta::META;
    assert_eq!(m.len(), 4);
    let only = without_id(m[0]);
    assert!(
        only.starts_with("type_leak(repeater=$crate::table_errors::Repeater,id=ID,context="),
        "{}",
        only
    );
    assert!(only.contains(",result=[\"type-leak-format-"), "{}", only);
    assert!(!table_of(m[0]).result.errors().is_empty());
    let mixed = without_id(m[1]);
    assert!(
        mixed.starts_with("type_leak(repeater=$crate::table_errors::Repeater,id=ID,context="),
        "{}",
        mixed
    );
    assert!(!table_of(m[1]).result.errors().is_empty());
    // No error.
    assert!(table_of(m[2]).result.errors().is_empty());
    // The entries: `OnlyErrors` has none, `Mixed` has one (`Local`, and not `Wrap<'_>`).
    assert_eq!(errors::only::T, ["[]"]);
    assert_eq!(entries_of(&table_of(m[1])), 1);
}

#[test]
fn without_a_repeater_and_with_nothing_to_report_there_is_no_type_leak_element() {
    // `Nothing` has no `repeater`, and nothing that a table would carry or type-leak would report:
    // its META has no `type_leak(..)` element at all (and `Entry::type_leak()` is `None`).
    let m = errors::meta::META;
    assert_eq!(m[3], "");
    assert!(!m[3].contains("type_leak"), "{}", m[3]);
    assert_eq!(errors::rows::ROWS[3], "-");
}
