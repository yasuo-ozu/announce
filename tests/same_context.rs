//! Items with a `repeater` and an error of type-leak (`defs::same_context`): the calls in the module
//! of the item, with `announce::same_context!` in the chain, compile and make the copies used here;
//! the calls from anywhere else are UI tests (`tests/ui_same_context.rs`).

use announce_tests::defs::same_context as s;
use announce_tests::defs::same_context::m;

#[test]
fn copies_made_in_the_module_of_the_items_work() {
    // `Base` is written as it was, `Local` through the repeater.
    let h = m::HolderCopy {
        t: m::inner::Local(1),
        a: m::inner::Local(2),
    };
    assert_eq!((h.t.0, h.a.0), (1, 2));
    // The value path of the discriminant too.
    assert_eq!(
        (m::ChoiceCopy::A as isize, m::ChoiceCopy::B as isize),
        (1, 2)
    );
    // An item with no error is copied as it is.
    assert_eq!(m::PlainCopy(m::inner::Local(5)).0 .0, 5);
}

#[test]
fn copies_made_in_front_of_the_item_in_a_macro_a_function_body_and_a_submodule_work() {
    let local = |n| m::inner::Local(n);
    assert_eq!(
        m::HolderBefore {
            t: local(7),
            a: local(8)
        }
        .a
        .0,
        8
    );
    assert_eq!(
        m::HolderForwarded {
            t: local(1),
            a: local(2)
        }
        .t
        .0,
        1
    );
    assert_eq!(
        m::child::HolderInChild {
            t: local(3),
            a: local(4)
        }
        .a
        .0,
        4
    );
    assert_eq!(m::in_fn(), 11);
    assert_eq!(s::in_a_fn_body(), 3);
}

#[test]
fn the_next_callback_gets_the_errors_accepted() {
    // `table_errors!` has a row `CAUSES/APPLY/ALLOWED` for each entry: the errors of type-leak
    // that remain, then `ok` or `error` for `Entry::item_resolved` on the item.
    assert_eq!(m::ROWS_BEFORE, ["Base/error/ok", "ONE/error/ok", "/ok/ok"]);
    assert_eq!(m::ROWS_AFTER, ["/ok/ok", "/ok/ok", "/ok/ok"]);
}

#[test]
fn in_an_expression_the_value_is_the_callbacks() {
    let text: String = m::context_in_expr().split_whitespace().collect();
    assert!(text.starts_with("pubstructHolder<T:Base>{"), "{}", text);
}

#[test]
fn the_check_goes_beside_an_impl() {
    assert_eq!(m::Methods.from_the_item(), 9);
}
