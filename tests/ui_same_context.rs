//! UI tests of `announce::same_context!`: an item with a `repeater` whose table has errors of
//! type-leak (a relative trait path in a bound, a relative value path in a discriminant) is used
//! as written by the next callback, and the call must be in the module of the item.

use subcrate::subcrate;

// `announce::same_context!` in a call requires that the call is in the module of the item. Each
// error of type-leak in the table of the item is an error at its tokens in the definition, with
// the call in the note; an item without errors passes anywhere. The calls in the module (also
// through a macro written there, in a function body and in a submodule with the names) compile,
// and the next callback copies the item as written.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    announce_test_ui_lib = ui_lib,
    should_error = "`const` items in this context need a name",
    should_error = "use absolute path: 'UiBase'",
    should_error = "the trait `without_the_names::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "`super::Item` is used outside its module `super`",
    should_error = "the trait `without_the_names::in_fn::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "`m::Item` is used outside its module `m`",
    should_error = "use absolute path: 'ONE'",
    should_error = "`m::Choice` is used outside its module `m`",
    should_error = "the trait `sibling::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "`super::m::Item` is used outside its module `super::m`",
    should_error = "`announce_test_ui_lib::m::Holder` is used outside its module `announce_test_ui_lib::m`",
    should_error = "the trait `sibling_fn::in_fn::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "the trait `in_expr::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "`shadowed::Item` is used outside its module `shadowed`",
    // `check_holder!` calls `$crate::m::Holder!`: a proc macro cannot tell which crate `$crate`
    // is, so the texts name the path without it.
    should_error = "`m::Holder` is used outside its module `m`",
    should_spanned = "UiBase",
    should_spanned = "ONE",
    should_spanned = "announce_test_ui_lib::check_holder!()",
    should_error = "aborting due to 14 previous errors\n",
)]
pub mod same_context {
    ::announce::define_repeater!(crate::__repeater);

    #[macro_use]
    mod m {
        pub struct UiLocal;
        pub trait UiBase {}

        const ONE: isize = 1;

        #[announce::announce(repeater = crate::__repeater)]
        pub struct Item<T: UiBase> {
            pub t: T,
            pub a: UiLocal,
        }

        #[announce::announce(repeater = crate::__repeater)]
        pub enum Choice {
            A = ONE,
        }

        // Nothing to accept: it passes anywhere.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct Plain(pub UiLocal);

        macro_rules! through_the_check {
            () => {
                crate::m::Item! { [crate::m::Item!, announce::same_context!] }
            };
        }

        // Fine: the module (also through a macro written here), a function body, and a submodule
        // that brings the names in scope. The callback copies the item as written.
        Item! { [Item!, announce::same_context!, announce_test_derive::resolved_copy!] InModule }
        through_the_check!();
        pub fn in_fn() {
            Item! { [Item!, announce::same_context!, announce_test_derive::resolved_copy!] InFn }
        }
        pub mod with_the_names {
            use super::*;

            Item! { [Item!, announce::same_context!] }

            pub fn in_fn() {
                Item! { [Item!, announce::same_context!] }
            }
        }

        // A submodule that does not: in an item and in a function body.
        mod without_the_names {
            super::Item! { [super::Item!, announce::same_context!] }

            pub fn in_fn() {
                super::Item! { [super::Item!, announce::same_context!] }
            }
        }

        // The check is an item, which cannot stand among the associated items of an `impl` or a
        // trait (the check goes beside the impl, `defs::same_context` in tests/src/lib.rs).
        pub struct S;

        impl S {
            Item! { [Item!, announce::same_context!] }
        }

        pub trait T {
            Item! { [Item!, announce::same_context!] }
        }
    }

    // From the parent module, in the middle of a chain: an error for each item with errors in
    // its table, none for `Plain`.
    m::Item! { [m::Item!, m::Choice!, m::Plain!, announce::same_context!, announce_test_derive::table_errors!] ROWS }

    // From a sibling module, also through the macro of `m`.
    mod sibling {
        super::m::Item! { [super::m::Item!, announce::same_context!] }

        through_the_check!();
    }

    // An item of another crate (`ui_lib`), also through its `$crate` macro: the error is at the
    // bound in the source of that crate (a note here: a subcrate has no source file to show).
    // `Plain` has no error.
    announce_test_ui_lib::m::Holder! { [announce_test_ui_lib::m::Holder!, announce::same_context!] }
    announce_test_ui_lib::m::Plain! { [announce_test_ui_lib::m::Plain!, announce::same_context!] }
    announce_test_ui_lib::check_holder!();

    // The forwarding macro of `m` in a function body outside the module, and from the parent module.
    mod sibling_fn {
        pub fn in_fn() {
            through_the_check!();
        }
    }

    through_the_check!();

    // In expression position (`(expr)`) the check is a block in front of the callback's value,
    // and fails at the cause as well; the passing case is `defs::same_context` in tests/src/lib.rs.
    macro_rules! expr_cb {
        ($($t:tt)*) => {
            0
        };
    }

    fn in_expr() -> u8 {
        m::Item! { (expr) [m::Item!, announce::same_context!, expr_cb!] }
    }

    // A module with an item named `diagnostic`: the attributes of the check do not see it. The
    // call in the module passes, also from a submodule that imports it, and the one outside fails
    // like any other.
    mod shadowed {
        pub trait UiBase {}
        pub mod diagnostic {}

        #[announce::announce(repeater = crate::__repeater)]
        pub struct Item<T: UiBase>(pub T);

        Item! { [Item!, announce::same_context!] }

        mod with_the_names {
            use super::*;

            Item! { [Item!, announce::same_context!] }
        }
    }

    shadowed::Item! { [shadowed::Item!, announce::same_context!] }
}

// One error for each distinct error of type-leak in the tables of a call, at its tokens in the
// definition (all of them underlined), worded like the errors of type-leak. The same error in
// several places is one (`UiBase` in the supertrait and in a method's bound, or in two bounds). An
// item whose table has no error, only a relative type that the repeater carries, has none.
#[subcrate(
    ::announce,
    should_error = "`m::Many` is used outside its module `m`",
    should_error = "use absolute path: 'UiBase'",
    should_error = "use absolute path: 'LEN'",
    should_error = "use absolute path: 'UiWrap<'_>'",
    should_error = "`m::InPrelude` is used outside its module `m`",
    should_error = "use absolute path: 'Clone'",
    should_error = "`m::InWhere` is used outside its module `m`",
    should_error = "`m::Twice` is used outside its module `m`",
    should_spanned = "UiBase",
    should_spanned = "LEN",
    should_spanned = "UiWrap<'_>",
    should_spanned = "Clone",
    // `Many` 3, `InPrelude` 1, `InWhere` 1 and `Twice` 1.
    should_error = "aborting due to 6 previous errors\n"
)]
pub mod same_context_errors {
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        pub trait UiBase {}
        pub struct UiLocal;
        pub struct UiWrap<'a>(pub &'a u8);
    }

    mod m {
        use super::inner::{UiBase, UiLocal, UiWrap};

        const LEN: usize = 4;

        // A trait path in the supertrait and in a bound, a value path in a default, and a relative
        // type with an elided lifetime.
        #[announce::announce(repeater = crate::__repeater)]
        pub trait Many: UiBase {
            const M: usize = LEN;
            fn f<T: UiBase>(&self, a: UiWrap<'_>, t: T);
        }

        // A name of the prelude, which a caller may shadow.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct InPrelude<T: Clone>(pub T);

        #[announce::announce(repeater = crate::__repeater)]
        pub struct InWhere<T>
        where
            T: UiBase,
        {
            pub t: T,
        }

        #[announce::announce(repeater = crate::__repeater)]
        pub struct Twice<T: UiBase, U: UiBase>(pub T, pub U);

        // The relative type is carried by the repeater: no error, no check.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct Carried(pub UiLocal);

        // Fine inside the module.
        Many! { [Many!, InPrelude!, InWhere!, Twice!, Carried!, announce::same_context!] }
    }

    m::Many! { [m::Many!, m::InPrelude!, m::Carried!, m::InWhere!, announce::same_context!] }
    m::Twice! { [m::Twice!, announce::same_context!] }
}

// A callback after `announce::same_context!` copies the item as written, so it fails to compile
// outside the module as well: rustc's own error at the name that does not resolve there, and the
// check of `same_context!` at the same tokens in the definition. (For a trait path in a bound
// rustc shows its own error only, as it does not go on to check the call.) The call in the module
// is fine.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "cannot find value `ONE` in this scope",
    should_error = "use absolute path: 'ONE'",
    should_error = "`m::Choice` is used outside its module `m`",
    should_spanned = "ONE",
    should_error = "aborting due to 2 previous errors"
)]
pub mod same_context_then_callback {
    ::announce::define_repeater!(crate::__repeater);

    mod m {
        const ONE: isize = 1;

        #[announce::announce(repeater = crate::__repeater)]
        pub enum Choice {
            A = ONE,
        }

        Choice! { [Choice!, announce::same_context!, announce_test_derive::resolved_copy!] InModule }
    }

    m::Choice! { [m::Choice!, announce::same_context!, announce_test_derive::resolved_copy!] FromParent }
}
