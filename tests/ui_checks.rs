//! UI tests: checks that fail, that do not answer the attribute query, and attributes
//! owned by checks.

use subcrate::subcrate;

#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this macro does not support tuple structs",
    should_spanned = "(u8, u8)",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod check_fails {
    #[announce::announce(announce_test_derive::no_tuple(needs named fields))]
    pub struct Pair(u8, u8);
}

// The checks run at the definition when the item has a derive of another trait too: the
// runner makes the trampoline, after the derive.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this macro does not support tuple structs",
    should_spanned = "(u8, u8)",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod check_fails_with_derive {
    #[announce::announce(announce_test_derive::no_tuple(needs named fields))]
    #[derive(Debug)]
    pub struct Pair(u8, u8);
}

// The error of a check is the only error: the check answers the query after it, so the query
// goes on, the item is emitted and the trampoline exists (the call of `Pair!` below finds it).
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this macro does not support tuple structs (here)",
    should_spanned = "(u8, u8)",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod check_error_keeps_the_item {
    macro_rules! callback {
        ($($t:tt)*) => {};
    }

    #[announce::announce(announce_test_derive::no_tuple(here))]
    pub struct Pair(u8, u8);

    Pair! { [Pair!, callback!] }

    fn announced<T: ?Sized + ::announce::Announce>() {}

    pub fn main() {
        let _ = Pair(1, 2);
        announced::<Pair>();
    }
}

// A check that reports with proc-macro-error: `abort!`. `#[proc_macro_error]` replaces the
// output of the macro with its errors and its dummy, and the check is built on
// `checker_with_dummy` with `proc_macro_error::set_dummy`, so the dummy is the answer to the
// query. The abort is the only error: the query goes on, the item is emitted and the trampoline
// exists (the call of `Pair!` below finds it).
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this macro does not support tuple structs (here)",
    should_spanned = "(u8, u8)",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod check_abort_keeps_the_item {
    macro_rules! callback {
        ($($t:tt)*) => {};
    }

    #[announce::announce(announce_test_derive::abort_no_tuple(here))]
    pub struct Pair(u8, u8);

    Pair! { [Pair!, callback!] }

    fn announced<T: ?Sized + ::announce::Announce>() {}

    pub fn main() {
        let _ = Pair(1, 2);
        announced::<Pair>();
    }
}

// The same check built on the plain `checker`: the abort replaces the answer to the query, so the
// item and its trampoline are not emitted, and the call of `Pair!` has no macro to find. It is
// the cascade that `checker_with_dummy` prevents (the case above).
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this macro does not support tuple structs (here)",
    should_spanned = "(u8, u8)",
    should_error = "cannot find macro `Pair` in this scope",
    should_spanned = "Pair",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod check_abort_without_a_dummy_loses_the_item {
    macro_rules! callback {
        ($($t:tt)*) => {};
    }

    #[announce::announce(announce_test_derive::abort_no_tuple_plain(here))]
    pub struct Pair(u8, u8);

    Pair! { [Pair!, callback!] }
}

// Two checks with one path, and different arguments: each gets its own, by its place in the
// list, and each runs once.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this macro does not support tuple structs (first)",
    should_error = "this macro does not support tuple structs (second)",
    should_spanned = "(u8, u8)",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod check_args_by_place {
    #[announce::announce(
        announce_test_derive::no_tuple(first),
        announce_test_derive::no_tuple(second)
    )]
    pub struct Pair(u8, u8);
}

// A check is called by `#[announce]` only. Called by hand, with the arguments and the item that
// an earlier version of announce passed, it says what it got and that it cannot be called so.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this check received something that is not the attribute query that `#[announce]` sends to its checks",
    should_spanned = ",",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod check_by_hand {
    announce_test_derive::no_tuple! { (), pub struct S { pub a: u8 } }
}

// A callback or a transformer that is listed in `#[announce(..)]`, which is for checks, gets the
// attribute query, and says that only a check answers it.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "this callback received the attribute query that `#[announce]` sends to its checks",
    should_spanned = "#[announce::announce(announce_test_derive::format_report)]",
    should_error = "this transformer received the attribute query that `#[announce]` sends to its checks",
    should_spanned = "#[announce::announce(announce::signature_only)]",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod check_is_a_callback {
    #[announce::announce(announce_test_derive::format_report)]
    pub struct S {
        pub a: u8,
    }

    #[announce::announce(announce::signature_only)]
    pub struct T {
        pub a: u8,
    }
}

// A `macro_rules!` check without the arm for the query (this one is written for the calls
// that an earlier version of announce made, `(ARGS), ITEM`): rustc reports the call, and `S` is
// not emitted until the check answers.
#[subcrate(
    ::announce,
    should_error = "no rules expected `[`",
    should_spanned = "#[announce::announce(check)]",
    should_spanned = "macro_rules! check",
    should_spanned = "(",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod check_rules_no_answer {
    macro_rules! check {
        (@announce_format "2" ($($args:tt)*), $($item:tt)*) => {};
    }

    #[announce::announce(check)]
    pub struct S {
        pub a: u8,
    }
}

#[subcrate(
    ::announce,
    should_error = "`Plain` is not announced",
    should_spanned = "Plain",
    should_spanned = "pub struct Plain",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod not_announced {
    pub struct Plain;
    fn announced<T: ?Sized + ::announce::Announce>() {}
    const _: () = {
        let _ = announced::<Plain>;
    };
}

// A check that owns `my_lib` sees the attributes and can reject them where the
// item is defined, also deep inside the item.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "`#[my_lib(bad)]` is not allowed",
    should_error = "`#[other(forbidden)]` is not allowed",
    should_spanned = "#[my_lib(bad)]",
    should_spanned = "#[other(forbidden)]",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod owned_bad {
    #[announce::announce(announce_test_derive::lib_check)]
    pub struct S {
        #[my_lib(fine)]
        pub a: u8,
        #[my_lib(bad)]
        pub b: u8,
    }

    // A second check, which owns other names; the first one's attributes pass.
    #[announce::announce(announce_test_derive::lib_check, announce_test_derive::other_check)]
    pub enum E {
        A(#[my_lib(fine)] u8),
        B {
            #[other(forbidden)]
            x: u8,
        },
    }
}

#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "announce: `Local` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "Local",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod owned_error_keeps_item {
    mod m {
        pub struct Local;
    }
    use m::Local;

    // The error of the type context is the only error: the item (without its owned
    // attributes) is still emitted, so the use of `S` below is fine.
    #[announce::announce(announce_test_derive::lib_check)]
    pub struct S {
        #[my_lib(skip)]
        pub a: Local,
    }

    pub fn main() {
        let _ = S { a: Local };
    }
}

// An attribute that no check owns is rustc's: it is not declared by any macro,
// so it is rejected, with or without checks.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "cannot find attribute `other` in this scope",
    should_error = "cannot find attribute `my_lib` in this scope",
    should_spanned = "other",
    should_spanned = "my_lib",
    should_error = "aborting due to 3 previous errors\n"
)]
pub mod owned_not_owned {
    #[announce::announce]
    pub struct A {
        #[my_lib(x)]
        pub a: u8,
    }

    #[announce::announce(announce_test_derive::no_tuple)]
    pub struct B {
        #[my_lib(x)]
        pub b: u8,
    }

    // The item's own attribute that is not owned either.
    #[announce::announce(announce_test_derive::lib_check)]
    pub struct C {
        #[other(x)]
        pub c: u8,
    }
}

// An owned attribute name must not be an attribute that rustc or a tool uses.
// A proc-macro check (`announce::check::checker`) reports it where the check is used.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "`doc` cannot be an owned attribute name",
    should_spanned = "#[announce::announce(announce_test_derive::doc_owner)]",
    should_error = "`cfg` cannot be an owned attribute name",
    should_spanned = "cfg",
    should_spanned = "#[announce::announce(cfg_owner)]",
    should_error = "`rustc_thing` cannot be an owned attribute name",
    should_spanned = "rustc_thing",
    should_spanned = "#[announce::announce(announce_owner)]",
    should_error = "aborting due to 3 previous errors\n"
)]
pub mod owned_reserved {
    #[announce::announce(announce_test_derive::doc_owner)]
    pub struct A {
        pub a: u8,
    }

    // A `macro_rules!` check reports it at `finish!`, at the name it wrote.
    macro_rules! cfg_owner {
        (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
            $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* attrs(cfg), ] { $($item)* } $state }
        };
    }

    #[announce::announce(cfg_owner)]
    pub struct B {
        pub b: u8,
    }

    macro_rules! announce_owner {
        (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
            $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* attrs(rustc_thing), ] { $($item)* } $state }
        };
    }

    #[announce::announce(announce_owner)]
    pub struct C {
        pub c: u8,
    }
}

// A check that answers wrongly: it adds something that is not `attrs(..)` to
// the state.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    should_error = "the attribute query was changed by a check",
    should_spanned = "oops",
    should_spanned = "#[announce::announce(bad_state)]",
    should_error = "the list of the attribute query is empty or does not start with a macro",
    should_spanned = "$np)? $(:: $ns)* ! { @announce_format \"2\" [] $key ! => [ $($meta)* ] { $($item)* } $state }",
    should_spanned = "#[announce::announce(drops_list, announce_test_derive::no_tuple)]",
    should_error = "the attribute query reached `finish!` with an empty list",
    should_spanned = ":: $ns)* ! { @announce_format \"2\" [] $key ! => [ $($meta)* ] { $($item)* } $state }",
    should_spanned = "#[announce::announce(drops_list)]",
    should_error = "the attribute query reached `finish!` with elements left in its list",
    should_spanned = ":: $ns)* ! { @announce_format \"2\" [ $($hp)? $(:: $hs)* ! , $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* ] { $($item)* } $state }",
    should_spanned = "#[announce::announce(keeps_head)]",
    should_error = "head_probe: the list does not start with `head_probe!`",
    should_spanned = "$np)? $(:: $ns)* ! { @announce_format \"2\" [ $($hp)? $(:: $hs)* ! , $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* ] { $($item)* } $state }",
    should_spanned = "#[announce::announce(keeps_head, announce_test_derive::head_probe)]",
    should_error = "the macro that is called is not the check at this place of the list of `#[announce]`",
    should_spanned = "$np)? $(:: $ns)* ! { @announce_format \"2\" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* ] { $($item)* } $state }",
    should_spanned = "#[announce::announce(drops_second, announce_test_derive::lib_check, announce_test_derive::no_tuple)]",
    should_error = "aborting due to 6 previous errors\n"
)]
pub mod owned_wrong_state {
    macro_rules! bad_state {
        (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
            $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* oops(my_lib), ] { $($item)* } $state }
        };
    }

    #[announce::announce(bad_state)]
    pub struct S {
        pub a: u8,
    }

    // A check that drops the rest of the list: `finish!` is never reached, and the
    // next check says so.
    macro_rules! drops_list {
        (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
            $($np)? $(:: $ns)* ! { @announce_format "2" [] $key ! => [ $($meta)* ] { $($item)* } $state }
        };
    }

    #[announce::announce(drops_list, announce_test_derive::no_tuple)]
    pub struct T {
        pub a: u8,
    }

    // The same, as the last check: `finish!` receives an empty list.
    #[announce::announce(drops_list)]
    pub struct U {
        pub a: u8,
    }

    // A check that forwards its list without dropping its own element (the head): the
    // list that the next macro receives is not headed by that macro. `finish!` wants
    // exactly `[ finish! ]` ...
    macro_rules! keeps_head {
        (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
            $($np)? $(:: $ns)* ! { @announce_format "2" [ $($hp)? $(:: $hs)* ! , $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* ] { $($item)* } $state }
        };
    }

    #[announce::announce(keeps_head)]
    pub struct V {
        pub a: u8,
    }

    // ... and a check that looks at its head finds the wrong macro there.
    #[announce::announce(keeps_head, announce_test_derive::head_probe)]
    pub struct W {
        pub a: u8,
    }

    // A check that leaves out the element after the next one. The next check is a proc-macro
    // check (`checker`), which finds its arguments by its place in the list. It gets
    // `[lib_check!, finish!]`, the list of the last of three checks, but the last check of
    // `#[announce]` is `no_tuple`: the list is not the one that `#[announce]` wrote.
    macro_rules! drops_second {
        (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! , $($mp:ident)? $(:: $ms:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
            $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* ] { $($item)* } $state }
        };
    }

    #[announce::announce(
        drops_second,
        announce_test_derive::lib_check,
        announce_test_derive::no_tuple
    )]
    pub struct X {
        pub a: u8,
    }
}
