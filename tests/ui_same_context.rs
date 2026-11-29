//! UI tests of `Entry::same_context_check`: an item with a `repeater` whose table has errors of
//! type-leak (a relative trait path in a bound, a relative value path in a discriminant) is
//! visited by a callback with `TypeLeak::resolve` (the entries through the repeater, the parts of
//! the errors as written), and the call must be in the module of the item. The callbacks are
//! `context_check!` and `context_copy!` of `announce_test_derive`.

use subcrate::subcrate;

// The check in a call requires that the call is in the module of the item. Each error of
// type-leak in the table of the item is an error at its tokens in the definition, with the call
// in the note; an item without errors passes anywhere. The calls in the module (also through a
// macro written there, and in a function body) compile, and the callback copies the item as
// written. A submodule is outside, also one with `use super::*`.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    announce_test_ui_lib = ui_lib,
    should_error = "`const` items in this context need a name",
    should_error = "`UiBase` is a trait path, and a Repeater carries types only",
    should_error = "relative path: resolves only in the module of `Item`",
    // A submodule with `use super::*`: with a trait of its own in the place of `UiBase`, and
    // without; and in a function body of it.
    should_error = "the trait `with_the_names::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "`Item` is used outside its module",
    should_error = "the trait `with_the_names_only::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "the trait `with_the_names_only::in_fn::_::announce_check::InModuleOf_Item` is not implemented",
    // A submodule without the names.
    should_error = "the trait `without_the_names::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "`super::Item` is used outside its module `super`",
    should_error = "the trait `without_the_names::in_fn::_::announce_check::InModuleOf_Item` is not implemented",
    // The parent module, with an error for the discriminant too.
    should_error = "`m::Item` is used outside its module `m`",
    should_error = "`ONE` is a path in a value, and a Repeater carries types only",
    should_error = "`m::Choice` is used outside its module `m`",
    // A sibling module, and a function body of another module.
    should_error = "the trait `sibling::_::announce_check::InModuleOf_Item` is not implemented",
    should_error = "`super::m::Item` is used outside its module `super::m`",
    should_error = "the trait `elsewhere::in_fn::_::announce_check::InModuleOf_Item` is not implemented",
    // Another crate.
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
    should_error = "aborting due to 18 previous errors\n",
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

        // Nothing to check: it passes anywhere.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct Plain(pub UiLocal);

        macro_rules! through_the_check {
            () => {
                crate::m::Item! { [crate::m::Item!, announce_test_derive::context_check!] }
            };
        }

        // Fine: the module (also through a macro written here) and a function body. The callback
        // copies the item as written.
        Item! { [Item!, announce_test_derive::context_copy!] InModule }
        through_the_check!();
        pub fn in_fn() {
            Item! { [Item!, announce_test_derive::context_copy!] InFn }
        }

        // A submodule that has the names with `use super::*` is outside. This one has a trait of
        // its own with the name that the bound of the item uses: the copy would bind it, and
        // the check is what tells.
        pub mod with_the_names {
            use super::*;

            pub trait UiBase {}

            Item! { [Item!, announce_test_derive::context_copy!] InChild }
        }

        // And one that only has the names, in an item and in a function body.
        pub mod with_the_names_only {
            use super::*;

            Item! { [Item!, announce_test_derive::context_check!] }

            pub fn in_fn() {
                Item! { [Item!, announce_test_derive::context_check!] }
            }
        }

        // A submodule that does not have the names: in an item and in a function body.
        mod without_the_names {
            super::Item! { [super::Item!, announce_test_derive::context_check!] }

            pub fn in_fn() {
                super::Item! { [super::Item!, announce_test_derive::context_check!] }
            }
        }

        // The check is an item, which cannot stand among the associated items of an `impl` or a
        // trait (the check goes beside the impl, `defs::same_context` in tests/src/lib.rs).
        pub struct S;

        impl S {
            Item! { [Item!, announce_test_derive::context_check!] }
        }

        pub trait T {
            Item! { [Item!, announce_test_derive::context_check!] }
        }
    }

    // From the parent module, in the middle of a chain: an error for each item with errors in
    // its table, none for `Plain`.
    m::Item! { [m::Item!, m::Choice!, m::Plain!, announce_test_derive::context_check!] }

    // From a sibling module, also through the macro of `m`.
    mod sibling {
        super::m::Item! { [super::m::Item!, announce_test_derive::context_check!] }

        through_the_check!();
    }

    // A function body of another module: the module of the body is that module.
    mod elsewhere {
        pub fn in_fn() {
            super::m::Item! { [super::m::Item!, announce_test_derive::context_check!] }
        }
    }

    // An item of another crate (`ui_lib`), also through its `$crate` macro: the error is at the
    // bound in the source of that crate (a note here: a subcrate has no source file to show).
    // `Plain` has no error.
    announce_test_ui_lib::m::Holder! { [announce_test_ui_lib::m::Holder!, announce_test_derive::context_check!] }
    announce_test_ui_lib::m::Plain! { [announce_test_ui_lib::m::Plain!, announce_test_derive::context_check!] }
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
    fn in_expr() -> &'static str {
        m::Item! { (expr) [m::Item!, announce_test_derive::context_text!] }
    }

    // A module with an item named `diagnostic`: the attributes of the check do not see it. The
    // call in the module passes, and the one outside fails like any other.
    mod shadowed {
        pub trait UiBase {}
        pub mod diagnostic {}

        #[announce::announce(repeater = crate::__repeater)]
        pub struct Item<T: UiBase>(pub T);

        Item! { [Item!, announce_test_derive::context_check!] }
    }

    shadowed::Item! { [shadowed::Item!, announce_test_derive::context_check!] }
}

// One error for each distinct error of type-leak in the tables of a call, at its tokens in the
// definition (all of them underlined), worded like the errors of type-leak. The same error in
// several places is one (`UiBase` in the supertrait and in a method's bound, or in two bounds). An
// item whose table has no error, only a relative type that the repeater carries, has none.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "`m::Many` is used outside its module `m`",
    should_error = "`UiBase` is a trait path, and a Repeater carries types only",
    should_error = "`LEN` is a path in a value, and a Repeater carries types only",
    should_error = "`UiWrap<'_>` cannot be leaked because of an elided lifetime, which a Repeater impl cannot name",
    should_error = "`m::InPrelude` is used outside its module `m`",
    should_error = "`Clone` is a trait path, and a Repeater carries types only",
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
        Many! { [Many!, InPrelude!, InWhere!, Twice!, Carried!, announce_test_derive::context_check!] }
    }

    m::Many! { [m::Many!, m::InPrelude!, m::Carried!, m::InWhere!, announce_test_derive::context_check!] }
    m::Twice! { [m::Twice!, announce_test_derive::context_check!] }
}

// The copy of `context_copy!` has the parts of the errors as written, so it fails to compile
// outside the module as well: rustc's own error at the name that does not resolve there, and the
// check at the same tokens in the definition. (For a trait path in a bound rustc shows its own
// error only, as it does not go on to check the call.) The call in the module is fine.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "cannot find value `ONE` in this scope",
    should_error = "`ONE` is a path in a value, and a Repeater carries types only",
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

        Choice! { [Choice!, announce_test_derive::context_copy!] InModule }
    }

    m::Choice! { [m::Choice!, announce_test_derive::context_copy!] FromParent }
}
