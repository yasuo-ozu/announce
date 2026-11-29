//! UI tests: the arguments of `#[announce]` and `define_repeater!`, the items it takes, and
//! errors of `announce::machinery`.

use subcrate::subcrate;

#[subcrate(
    ::announce,
    should_error = "announce: `u8` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "u8",
    should_error = "announce: `allow_std_prelude` takes `true` or `false`",
    should_spanned = "yes",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod allow_options {
    // `allow_primitive = false`: primitives need a repeater (or cannot be used).
    #[announce::announce(allow_primitive = false)]
    pub struct NoPrim {
        pub a: u8,
    }

    // `allow_std_prelude = true` accepts prelude names, also with generic
    // arguments (`Vec<u8>`): no error here.
    #[announce::announce(allow_std_prelude = true)]
    pub struct PreludeGeneric {
        pub v: Vec<u8>,
    }

    #[announce::announce(allow_std_prelude = yes)]
    pub struct BadValue;
}

#[subcrate(
    ::announce,
    should_error = "#[announce] supports struct, enum, union, trait, type alias and inline mod items",
    should_spanned = "fn f() {}",
    should_error = "announce: unknown option `macro_nam`",
    should_spanned = "macro_nam",
    should_error = "#[announce] supports only inline modules",
    should_spanned = "mod m;",
    should_error = "aborting due to 3 previous errors\n"
)]
pub mod bad_items {
    #[announce::announce]
    fn f() {}

    #[announce::announce(macro_nam = X)]
    struct S;

    // Through a macro, so that rustfmt does not look for the file of `m`.
    macro_rules! items {
        ($($t:tt)*) => { $($t)* };
    }

    items! {
        #[announce::announce]
        mod m;
    }
}

// `#[announce]` reads only the kind and the name of the item;
// its syntax is checked once, by the hidden derive. The errors are the same as when
// the attribute parsed the item itself: rustc's own parse error of the source, and
// `syn`'s at the same token, one for each item.
#[subcrate(
    ::announce,
    should_error = "expected type, found `,`",
    should_spanned = ",",
    should_error = "expected type, found `;`",
    should_spanned = ";",
    should_error = "expected one of: `for`, parentheses",
    should_error = "aborting due to 4 previous errors\n"
)]
pub mod item_syntax {
    // The test file must parse: the items reach rustc's parser through a macro.
    macro_rules! items {
        ($($t:tt)*) => { $($t)* };
    }

    items! {
        #[announce::announce]
        pub struct S {
            pub a: ,
        }
    }

    items! {
        #[announce::announce(announce = ::announce)]
        pub trait T {
            fn f(&self) -> ;
        }
    }
}

#[subcrate(
    ::announce,
    should_error = "announce: unknown option `export_name`",
    should_spanned = "export_name",
    should_error = "announce: unknown option `marker`",
    should_spanned = "marker",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod removed_options {
    #[announce::announce(export_name = Hidden)]
    pub struct A;

    #[announce::announce(marker = false)]
    pub struct B;
}

// `crate = ..` is an error at the key that says to write `announce = ..`, not "unknown announce
// option".
#[subcrate(
    ::announce,
    should_error = "announce: `crate = ..` is renamed: write `announce = ..`",
    should_spanned = "crate",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod crate_option_renamed {
    #[announce::announce(crate = ::announce)]
    pub struct S;
}

// The renamed option is the only error. The item is announced with `announce = ..` taken from it,
// so its trampoline is there: a use of it from another module compiles, and is no "cannot find macro
// `S`" at each use (as with an item that is not announced).
#[subcrate(
    ::announce,
    should_error = "announce: `crate = ..` is renamed: write `announce = ..`",
    should_spanned = "crate",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod crate_option_renamed_uses {
    macro_rules! cb {
        ($($t:tt)*) => {};
    }

    pub mod defs {
        #[announce::announce(crate = ::announce)]
        pub struct S;
    }

    pub mod user {
        // The item is there, and so is the trampoline.
        pub fn f(_: super::defs::S) {}

        super::defs::S! { [super::defs::S!, cb!] }
    }
}

// The path to `announce` is `::announce` unless `announce = ..` says otherwise: `Cargo.toml` is not
// read, so a crate that reaches `announce` under another name (a renamed dependency, here a library
// that re-exports it) must write the path. Without it the generated code names a crate that is not
// there. The cases that work, with the option, are those of `tests/renamed`.
#[subcrate(
    announce_test_machinery_lib = machinery_lib,
    should_error = "cannot find `announce` in the list of imported crates",
    should_spanned = "#[announce_test_machinery_lib::announce::announce]",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod announce_under_another_name {
    #[announce_test_machinery_lib::announce::announce]
    pub struct S;
}

// An option given twice in one attribute is an error at the second key, not a silent last-wins.
#[subcrate(
    ::announce,
    should_error = "announce: `macro_name` is given twice",
    should_spanned = "macro_name",
    should_error = "announce: `emit_item` is given twice",
    should_spanned = "emit_item",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod key_given_twice {
    #[announce::announce(macro_name = A, macro_name = B)]
    pub struct S;

    #[announce::announce(emit_item = false, emit_item = true)]
    pub struct T;
}

// The same option twice with the same value is one: a macro that adds it to an attribute may not
// see that it is there. Every error in the options is reported at once, each at its own tokens.
#[subcrate(
    ::announce,
    should_error = "announce: unknown option `bogus`",
    should_spanned = "bogus",
    should_error = "announce: `layout` is `auto`, `single` or `direct`",
    should_spanned = "fast",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod every_option_error_at_once {
    #[announce::announce(announce = ::announce, announce = ::announce, bogus = 1, layout = fast)]
    pub struct S;

    // An error in the options keeps the item: its uses compile, and the errors are the only ones.
    pub fn a(_: S) {}
}

// A `meta` entry (or a check) with the bare name of an element that announce writes in META
// (`mock`, `type_leak`, `attrs`) is an error at the name: the readers of META would take it for
// announce's own. A path (`my_lib::mock`) is the definer's own and is fine.
#[subcrate(
    ::announce,
    should_error = "announce: `mock` is the name of an element that announce writes in META; use a path, such as `my_lib::mock`",
    should_spanned = "mock",
    should_error = "announce: `type_leak` is the name of an element that announce writes in META; use a path, such as `my_lib::type_leak`",
    should_spanned = "type_leak",
    should_error = "announce: `attrs` is the name of an element that announce writes in META; use a path, such as `my_lib::attrs`",
    should_spanned = "attrs",
    should_error = "aborting due to 3 previous errors\n"
)]
pub mod reserved_meta_names {
    #[announce::announce(meta = mock(my_lib::Thing))]
    pub struct A;

    #[announce::announce(meta = type_leak(v1))]
    pub struct B;

    #[announce::announce(meta = attrs(must_use))]
    #[must_use]
    pub struct C;

    // A path is fine.
    #[announce::announce(meta = my_lib::mock(x), meta = my_lib::attrs)]
    pub struct D;
}

// Errors of `announce::machinery` come back as `compile_error!` tokens.
#[subcrate(
    announce_test_machinery_lib = machinery_lib,
    should_error = "announce: unknown option `macro_nam`",
    should_spanned = "macro_nam",
    should_error = "expected `struct`",
    should_spanned = "fn",
    // The errors of type-leak and the relative types are errors at the definition through the
    // machinery too: in type-leak's own words at the user's tokens, and in announce's, at the
    // user's type.
    should_error = "`Base` is a trait path, and a Repeater carries types only",
    should_spanned = "Base",
    should_error = "announce: `Local` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "Local",
    should_error = "aborting due to 4 previous errors\n"
)]
pub mod machinery_errors {
    use announce_test_machinery_lib::tracked;

    #[tracked(macro_nam = X)]
    pub struct A {
        pub a: u8,
    }

    #[tracked]
    fn not_an_item() {}

    pub trait Base {}
    pub struct Local;

    #[tracked(announce = ::announce_test_machinery_lib::announce)]
    pub struct Bounded<T: Base> {
        pub t: T,
        pub l: Local,
    }
}

// `define_repeater!` takes the path of a module of the crate.
#[subcrate(
    ::announce,
    should_error = "expected `define_repeater!(<path>)`",
    should_error = "the old form `define_repeater!(pub Repeater)` is gone",
    should_error = "the path of the Repeater module starts with `crate` or `$crate`: `Repeater`",
    should_error = "the path of the Repeater module ends with the name of the module: `crate`",
    should_spanned = "::announce::define_repeater!()",
    should_spanned = "pub",
    should_spanned = "extra",
    should_spanned = "Repeater",
    should_spanned = "crate",
    should_spanned = "<",
    should_error = "aborting due to 6 previous errors\n"
)]
pub mod define_repeater_misuse {
    // Nothing, and the form with a visibility and a name.
    ::announce::define_repeater!();
    ::announce::define_repeater!(pub Repeater);
    // A path and more; a name that is no path of this crate and no module name (type-leak's
    // errors at the path); arguments.
    ::announce::define_repeater!(crate::__repeater extra);
    ::announce::define_repeater!(Repeater);
    ::announce::define_repeater!(crate);
    ::announce::define_repeater!(crate::__repeater<u8>);
}

// The path is the module where the macro is called: a copy in another crate reaches the traits by
// that path. A path to nothing is an error at the path (the first name that is missing), and not
// in a copy, far from here.
#[subcrate(
    ::announce,
    should_error = "E0433",
    should_spanned = "detail",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod define_repeater_path_to_nothing {
    // The module is `crate::other::__repeater`, and `crate::detail` is not there.
    pub mod other {
        ::announce::define_repeater!(crate::detail::__repeater);
    }
}

// The path of another repeater module is a mismatch of types, at the last name of the path.
#[subcrate(
    ::announce,
    should_error = "mismatched types",
    should_spanned = "__repeater",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod define_repeater_path_of_another {
    pub mod first {
        ::announce::define_repeater!(crate::first::__repeater);
    }

    pub mod second {
        ::announce::define_repeater!(crate::first::__repeater);
    }
}

// Two repeater modules of one crate may have the same name: each is at a path of its own.
#[subcrate(::announce, announce_test_derive = derive)]
pub mod define_repeater_same_name_twice {
    pub mod first {
        pub struct Local;
        ::announce::define_repeater!(crate::first::__repeater);

        #[announce::announce(repeater = crate::first::__repeater)]
        pub struct One {
            pub a: Local,
        }
    }

    pub mod second {
        pub struct Local;
        ::announce::define_repeater!(crate::second::__repeater);

        #[announce::announce(repeater = crate::second::__repeater)]
        pub struct Two {
            pub a: Local,
        }
    }

    first::One! { [first::One!, ::announce_test_derive::resolved_copy!] OneCopy }
    second::Two! { [second::Two!, ::announce_test_derive::resolved_copy!] TwoCopy }

    pub fn main() {
        let _ = (OneCopy { a: first::Local }, TwoCopy { a: second::Local });
    }
}

#[subcrate(
    ::announce,
    should_error = "`repeater` is not supported on type aliases",
    should_error = "`repeater` is supported on struct, enum, union and trait items",
    should_spanned = "crate::__repeater",
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod repeater_unsupported {
    ::announce::define_repeater!(crate::__repeater);

    #[announce::announce(repeater = crate::__repeater)]
    pub type Alias = ::core::option::Option<u8>;

    #[announce::announce(repeater = crate::__repeater)]
    pub mod m {
        pub struct S;
    }
}

#[subcrate(
    ::announce,
    should_error = "`repeater` must be a module of this crate defined by define_repeater!",
    should_spanned = "__repeater",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod type_leak_misuse {
    ::announce::define_repeater!(crate::__repeater);

    // Relative repeater paths would resolve at the caller.
    #[announce::announce(repeater = __repeater)]
    pub struct S;
}

// The sentinel of an announced struct, enum or union (`#[derive]` makes the runner, so the
// announcement emits one) is not a use of the type: a private item that nothing uses is
// reported as unused, as it would be without `#[announce]`. A sentinel that names the type in
// the body of a function would make the lint blame the field (`field `0` is never read`)
// instead of the struct.
//
// A UI subcrate is compiled with `--cap-lints warn`, so the denied lint is a warning here.
#[subcrate(
    ::announce,
    should_warn = "struct `S` is never constructed",
    should_spanned = "S",
    should_warn = "enum `E` is never used",
    should_spanned = "E",
    should_warn = "the lint level is defined here",
    should_spanned = "dead_code",
    should_warn = "2 warnings emitted\n"
)]
pub mod unused_announced_struct {
    #![deny(dead_code)]

    #[::announce::announce]
    #[derive(Clone)]
    struct S(u8);

    #[::announce::announce]
    #[derive(Clone)]
    enum E {
        A,
    }
}

// An item-level `#[cfg]` that is false in the defining crate removes the item, and
// with it the trampoline: there is no `Gone!` to call (`gone` in `defs`).
// The names come in through globs, so that the error is the plain "cannot find
// macro": a path call would add rustc's notes about configured-out items, which word
// differently from one rustc to the next.
#[subcrate(
    ::announce,
    announce_test_defs = defs,
    should_error = "cannot find macro `AnnounceFirst` in this scope",
    should_spanned = "AnnounceFirst",
    should_error = "cannot find macro `CfgFirst` in this scope",
    should_spanned = "CfgFirst",
    should_error = "cannot find macro `GoneWithoutX` in this scope",
    should_spanned = "GoneWithoutX",
    should_error = "aborting due to 3 previous errors\n"
)]
pub mod cfg_gone {
    #[allow(unused_imports)]
    use announce_test_defs::gone::*;
    #[allow(unused_imports)]
    use announce_test_defs::kinds::*;

    macro_rules! cb {
        ($($t:tt)*) => {};
    }

    // `#[announce]` first, then a false `#[cfg]`.
    AnnounceFirst! { [announce_test_defs::gone::AnnounceFirst!, cb!] }

    // A false `#[cfg]` before `#[announce]`: the attribute macro never runs.
    CfgFirst! { [announce_test_defs::gone::CfgFirst!, cb!] }

    // The `cfg(test)` of `defs` is off there (a subcrate is not built with `cfg(test)`),
    // whatever this crate has.
    GoneWithoutX! { [announce_test_defs::kinds::GoneWithoutX!, cb!] }

    // A true `#[cfg]` leaves the trampoline: the call below resolves (and is the only
    // one of the four that does; trampoline.rs expands it).
    Present! { [announce_test_defs::gone::Present!, cb!] }
}
