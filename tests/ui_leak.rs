//! UI tests: names that do not resolve outside the module of the item, and what a `repeater`
//! cannot carry. Without a `repeater` nothing is carried: an item with types that need one has an
//! error of announce's at each of those types, and every error of type-leak is an error at the
//! definition, in type-leak's own words (`leak_definition_errors`). With a `repeater`
//! the errors of type-leak are not the definition's: it compiles, and the consumer that applies the
//! table reports them (`leak_at_the_consumer`). A const generic of a type that is not a primitive
//! is one of them: the type that uses it is no entry (`leak_errors`, `leak_unsupported`,
//! `leak_at_the_consumer`). An entry that names `Self` has an impl, and compiles
//! (`leak_not_carried`, `prelude_assoc`), unless the item is a `mock`: it is not emitted, so
//! the impl would name an item that is not there (`mock_self`).

use subcrate::subcrate;

// An item without a `repeater` that has relative types has one error at each of them (once for
// the same text); the item is still emitted. A type alias takes no `repeater`, and says so. The errors of
// type-leak (a trait path, a value path, a type that type-leak cannot leak) are reported at the
// definition too when there is no `repeater` (`leak_definition_errors`), and carried to the
// callback with one (`leak_at_the_consumer`).
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    announce_test_ui_lib = ui_lib,
    should_error = "announce: `UiLocal` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "UiLocal",
    // Both types of `Sub`, one error each: `UiLocal` and `[u8; LEN]`.
    should_error = "announce: `[u8; LEN]` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "[u8; LEN]",
    should_error = "announce: `Option<(UiArr<{ LEN }>, T)>` is relative to this crate, so it may not resolve where a callback copies the item, and a type alias takes no `repeater`: write it with an absolute path",
    should_spanned = "Option<(UiArr<{ LEN }>, T)>",
    // `UiLocal` of `Plain`, `Runner`, `Twice`, `Checked`, `Sub` and `FromLibrary`, `[u8; LEN]` of
    // `Sub`, and the right-hand side of `Alias`.
    should_error = "aborting due to 8 previous errors\n"
)]
pub mod leak_errors {
    #[macro_export]
    macro_rules! plain_check {
        (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
            $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* ] { $($item)* } $state }
        };
        (@announce_format "2" ($($args:tt)*), $($item:tt)*) => {};
    }
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        #[derive(Clone)]
        pub struct UiLocal;
        pub struct UiOther;
        pub trait UiBase {}
        pub struct UiWrap<'a>(pub &'a u8);
        pub type UiIdx = usize;
        pub struct UiArr<const N: usize>(pub [u8; N]);
    }

    mod d {
        use super::inner::{UiArr, UiBase, UiIdx, UiLocal, UiOther};

        const LEN: usize = 4;

        #[announce::announce]
        pub struct Plain {
            pub a: UiLocal,
        }

        // With a derive, which the runner waits for.
        #[announce::announce]
        #[derive(Clone)]
        pub struct Runner {
            pub a: UiLocal,
        }

        // Two announcements make one error, not two.
        #[announce::announce]
        #[announce::announce(meta = my_lib::info)]
        pub struct Twice {
            pub a: UiLocal,
        }

        // Checks of other crates, and one that owns an attribute: the item is emitted without it.
        #[announce::announce(crate::plain_check, announce_test_derive::lib_check)]
        #[derive(Clone)]
        pub struct Checked {
            #[my_lib(skip)]
            pub a: UiLocal,
        }

        // Two relative types, an error each: an array length makes the type relative.
        #[announce::announce]
        pub trait Sub {
            fn f(&self, b: UiLocal, c: [u8; LEN]);
        }

        // The right-hand side of a type alias.
        #[announce::announce]
        pub type Alias<T> = Option<(UiArr<{ LEN }>, T)>;

        // A `repeater` carries the relative types: fine here. The trait path and the value are
        // errors of type-leak, which the consumer reports.
        #[announce::announce(repeater = crate::__repeater)]
        pub trait WithRepeater: UiBase {
            const M: usize = LEN;
            fn f(&self, a: UiOther, c: [u8; LEN]);
        }

        // A const generic of a type that is no primitive: type-leak's error, in the table. The
        // definition compiles (`leak_at_the_consumer` has the error at the consumer).
        #[announce::announce(repeater = crate::__repeater)]
        pub struct ConstTy<const N: UiIdx>(pub UiArr<N>);

        // A macro of a library announces the user's item: the error is at the user's type.
        announce_test_ui_lib::announced! {
            pub struct FromLibrary {
                pub a: UiLocal,
            }
        }

        // Fine: a `repeater` that carries everything, absolute paths.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct Carried {
            pub a: UiLocal,
        }

        #[announce::announce]
        pub struct Absolute {
            pub a: crate::inner::UiLocal,
        }
    }

    pub fn main() {
        // The items are there, without the attribute that a check owns.
        let _ = d::Runner { a: inner::UiLocal }.clone();
        let _ = d::Checked { a: inner::UiLocal }.clone();
    }

    // The errors of type-leak are no error here: with a `repeater` the definitions compile, a
    // const generic of a type that is no primitive too.
    mod e {
        use super::inner::{UiArr, UiBase, UiLocal, UiWrap};

        const N: usize = 4;

        // Only `f` has a lifetime that is in its return type alone.
        #[announce::announce(repeater = crate::__repeater)]
        pub trait Lifetimes {
            fn g<'a>(&self, a: UiWrap<'a>);
            fn f<'a>(&self, a: UiWrap<'a>) -> &'a u8;
        }

        // The const generic that no repeater carries (and the trait path): errors of the table.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct Encoded<T: UiBase, const N: crate::inner::UiIdx>(pub UiArr<N>, pub T);

        // The `N` of the default is the constant, not the parameter of `f`.
        #[announce::announce(repeater = crate::__repeater)]
        pub trait Scoped {
            const M: usize = N;
            fn f<const N: usize>(&self);
        }

        macro_rules! ty {
            ($($t:tt)*) => {
                u8
            };
        }

        // The macro call with the `Self` in it is underlined where it is written.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct InMacro<T = ty!(Self)>(pub T, pub UiLocal);
    }
}

// A relative type that names `Self` is carried: its impl is for what `Self` means (`()` with the
// item's type for a `pub` struct, enum or union, the item for another one, any implementor for a
// trait), so these definitions compile. A consumer in another crate resolves them
// (`tests/type_leak.rs`).
#[subcrate(::announce)]
pub mod leak_not_carried {
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        pub struct G<T>(pub T);
        pub struct Wrap<'a>(pub &'a u8);
    }
    use inner::{Wrap, G};

    // A relative type may name `Self` or `Self::A` (a struct's `Self::A` has no valid form to show
    // here: see the unit tests of announce-macros).
    #[announce::announce(repeater = crate::__repeater)]
    pub trait SelfInside {
        fn f(&self) -> G<Self>
        where
            Self: ::core::marker::Sized;
    }

    #[announce::announce(repeater = crate::__repeater)]
    pub trait SelfAssoc {
        type A;
        fn g(&self) -> G<Self::A>;
    }

    // `Self`, and `Self::Out`, are fine on their own and inside absolute types.
    #[announce::announce(repeater = crate::__repeater)]
    pub trait SelfAlone {
        type Out;
        fn f(&self) -> Self::Out;
        fn g(&self) -> ::std::boxed::Box<Self::Out>;
    }

    // What type-leak cannot leak is no error here: the part is copied as written, and the
    // definition compiles. An elided lifetime keeps a relative type from being leaked. (A
    // definition without a `repeater` carries none of this: it is an error there.)
    #[announce::announce(repeater = crate::__repeater)]
    pub trait Elided {
        fn f(&self, a: Wrap<'_>);
    }
}

// A crate that copies its own item with a `repeater` needs no lint allow: the copy that
// `Entry::item_resolved` makes has plain trait projections of the repeater's module, and no macro
// in a type. The crate below has no `allow` and builds: it copies a struct and a trait, with a
// type parameter and const parameters (the `bool` one is in a slot).
#[subcrate(::announce, announce_test_derive = derive)]
pub mod copy_in_the_defining_crate {
    ::announce::define_repeater!(crate::__repeater);

    pub mod inner {
        pub struct Local;
        pub struct Wrap<T, const B: bool>(pub T);
        pub struct Cells<const N: usize, const U: u128>(pub [u8; N]);
    }
    use inner::{Cells, Local, Wrap};

    #[announce::announce(repeater = crate::__repeater)]
    pub struct Item<T, const B: bool, const N: usize, const U: u128> {
        pub a: Wrap<T, B>,
        pub b: Local,
        pub c: Cells<N, U>,
    }

    #[announce::announce(repeater = crate::__repeater)]
    pub trait Make<T> {
        fn wrap(&self) -> Wrap<T, true>;
        fn local(&self) -> Local;
    }

    Item! { [Item!, ::announce_test_derive::resolved_copy!] ItemCopy }
    Make! { [Make!, ::announce_test_derive::resolved_copy!] MakeCopy }

    pub fn main() {
        let copy = ItemCopy::<u8, false, 2, 7> {
            a: Wrap(1),
            b: Local,
            c: Cells([1, 2]),
        };
        let _ = (copy.a.0, copy.c.0);
        struct Maker;
        impl MakeCopy<u8> for Maker {
            fn wrap(&self) -> Wrap<u8, true> {
                Wrap(2)
            }
            fn local(&self) -> Local {
                Local
            }
        }
        let _ = (Maker.wrap().0, Maker.local());
    }
}

// A callback copies a primitive name as written (`u8`: `allow_primitive`, or the type of a const
// parameter), so it means the primitive wherever the callback writes it. The definition checks
// that its module has not shadowed the name (type-leak's `Leaker::assertions()`): `struct u8;`
// there is an error at the definition, at the name in each item that copies it (rustc says that
// the primitive `u8` is not `shadows::u8`). Each case has its own primitive, so that
// `should_spanned` pins the position of each. Where nothing shadows them, the same items compile.
#[subcrate(
    ::announce,
    should_error = "mismatched types",
    should_error = "one `u8` is a primitive defined by the language",
    should_error = "one `u16` is a primitive defined by the language",
    should_error = "one `u32` is a primitive defined by the language",
    // No repeater and nothing to carry, a repeater with a table, and no repeater with a type
    // that no table is made of.
    should_spanned = "u8",
    should_spanned = "u16",
    should_spanned = "u32",
    should_error = "aborting due to 3 previous errors\n"
)]
pub mod shadowed_primitive {
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        pub struct Local;
    }

    #[allow(non_camel_case_types)]
    mod shadows {
        use super::inner::Local;

        pub struct u8;
        pub struct u16;
        pub struct u32;

        // No repeater, and nothing but primitives and absolute paths: no table.
        #[announce::announce]
        pub struct Plain {
            pub a: u8,
        }

        // A repeater carries `Local`, and the primitive stays as written.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct Repeated {
            pub a: u16,
            pub b: Local,
        }

        // A trait object, and no repeater: no table, and the check all the same.
        #[announce::announce]
        pub struct NoTable {
            pub a: ::std::boxed::Box<dyn ::core::fmt::Debug>,
            pub b: u32,
        }

        // Without a primitive there is nothing to check.
        #[announce::announce]
        pub struct Nothing {
            pub a: ::std::string::String,
        }
    }

    mod fine {
        use super::inner::Local;

        #[announce::announce]
        pub struct Plain {
            pub a: u8,
        }

        #[announce::announce(repeater = crate::__repeater)]
        pub struct Repeated {
            pub a: u16,
            pub b: Local,
        }

        #[announce::announce]
        pub struct NoTable {
            pub a: ::std::boxed::Box<dyn ::core::fmt::Debug>,
            pub b: u32,
        }
    }
}

// With a `repeater`, the errors of type-leak are the consumer's. Each definition compiles (the part
// that type-leak cannot leak is copied as written, and travels in the table as an error); a
// callback that applies the table (`apply_leak!` calls `Entry::item_resolved`) reports each at its
// tokens in the definition, in type-leak's own words. The table also has the impls of the entries.
#[subcrate(
    ::announce,
    announce_test_derive = derive,
    // A relative trait bound, a relative value path, a relative lifetime `'_` and a prelude name
    // (a trait in a bound) without `allow_std_prelude`.
    should_error = "`UiBase` is a trait path, and a Repeater carries types only",
    should_spanned = "UiBase",
    should_error = "`UiWrap<'_>` cannot be leaked because of an elided lifetime, which a Repeater impl cannot name",
    should_spanned = "UiWrap<'_>",
    should_error = "`LEN` is a path in a value, and a Repeater carries types only",
    should_spanned = "LEN",
    should_error = "`Clone` is a trait path, and a Repeater carries types only",
    should_spanned = "Clone",
    // A const generic of a type that is no primitive: the type that uses it.
    should_error = "`UiArr<N>` cannot be leaked because of a const parameter of a non-primitive type, which a Repeater cannot pass",
    should_spanned = "UiArr<N>",
    should_error = "aborting due to 5 previous errors\n"
)]
pub mod leak_at_the_consumer {
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        pub trait UiBase {}
        pub struct UiWrap<'a>(pub &'a u8);
        pub struct UiOther;
        pub type UiIdx = usize;
        pub struct UiArr<const N: usize>(pub [u8; N]);
    }

    pub mod d {
        use super::inner::{UiArr, UiBase, UiOther, UiWrap};

        const LEN: usize = 4;

        // A repeater and no relative type: the table has the error only.
        #[announce::announce(repeater = crate::__repeater)]
        pub trait RelativeTrait: UiBase {
            fn f(&self) -> u8;
        }

        #[announce::announce(repeater = crate::__repeater)]
        pub trait RelativeValue {
            const M: usize = LEN;
        }

        #[announce::announce(repeater = crate::__repeater)]
        pub struct PreludeBound<T: Clone>(pub T);

        // With a repeater: the table has the impls of `UiOther`, and the error.
        #[announce::announce(repeater = crate::__repeater)]
        pub trait Elided {
            fn f(&self, a: UiWrap<'_>, b: UiOther);
        }

        // The repeater carries a const by its primitive type only: `UiArr<N>` is no entry, and the
        // table has the error. The definition compiles.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct ConstTy<const N: crate::inner::UiIdx>(pub UiArr<N>);

        // Fine: the way out of a prelude name, and the absolute path.
        #[announce::announce(allow_std_prelude = true)]
        pub struct PreludeAllowed<T: Clone>(pub T);

        #[announce::announce]
        pub trait PreludeAbsolute {
            const X: ::core::option::Option<u8> = ::core::option::Option::None;
        }
    }

    // Each consumer is in a module of its own, where the relative names are not in scope. The ones
    // that are fine emit their items (`apply_leak!` applies the table to them).
    mod a {
        super::d::RelativeTrait! { [super::d::RelativeTrait!, announce_test_derive::apply_leak!] Rows }
    }
    mod b {
        super::d::RelativeValue! { [super::d::RelativeValue!, announce_test_derive::apply_leak!] Rows }
    }
    mod c {
        super::d::PreludeBound! { [super::d::PreludeBound!, announce_test_derive::apply_leak!] Rows }
    }
    mod f {
        super::d::Elided! { [super::d::Elided!, announce_test_derive::apply_leak!] Rows }
    }
    mod g {
        super::d::ConstTy! { [super::d::ConstTy!, announce_test_derive::apply_leak!] Rows }
    }
    mod fine {
        super::d::PreludeAllowed! { [super::d::PreludeAllowed!, announce_test_derive::apply_leak!] C }
        super::d::PreludeAbsolute! { [super::d::PreludeAbsolute!, announce_test_derive::apply_leak!] D }
    }
}

// Without a `repeater` nothing is carried: every error of type-leak is an error at the definition,
// in type-leak's own words and at its own tokens, and so is announce's own error (one at each
// relative type), all of an item at once. The same items with a `repeater` compile (`Carries*`),
// and the errors go to the callback (`leak_at_the_consumer`).
#[subcrate(
    ::announce,
    should_error = "`UiBase` is a trait path, and a Repeater carries types only",
    should_spanned = "UiBase",
    should_error = "announce: `UiLocal` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "UiLocal",
    should_error = "`UiWrap<'_>` cannot be leaked because of an elided lifetime, which a Repeater impl cannot name",
    should_spanned = "UiWrap<'_>",
    should_error = "`LEN` is a path in a value, and a Repeater carries types only",
    should_spanned = "LEN",
    should_error = "`Clone` is a trait path, and a Repeater carries types only",
    should_spanned = "Clone",
    // `OnlyTrait` 1, `Mixed` 3, `RelativeValue` and `PreludeBound` 1 each.
    should_error = "aborting due to 6 previous errors\n"
)]
pub mod leak_definition_errors {
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        pub trait UiBase {}
        pub struct UiLocal;
        pub struct UiWrap<'a>(pub &'a u8);
    }

    mod d {
        use super::inner::{UiBase, UiLocal, UiWrap};

        const LEN: usize = 4;

        // A relative trait path in a bound: type-leak's text, at the bound.
        #[announce::announce]
        pub struct OnlyTrait<T: UiBase>(pub T);

        // A relative type (announce's, at the type) and two errors of type-leak: all at once.
        #[announce::announce]
        pub trait Mixed: UiBase {
            fn f(&self, a: UiLocal, b: UiWrap<'_>);
        }

        #[announce::announce]
        pub trait RelativeValue {
            const M: usize = LEN;
        }

        #[announce::announce]
        pub struct PreludeBound<T: Clone>(pub T);

        // The same items with a `repeater` compile: the errors are the callback's.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct CarriesTrait<T: UiBase>(pub T);

        #[announce::announce(repeater = crate::__repeater)]
        pub trait CarriesMixed: UiBase {
            fn f(&self, a: UiLocal, b: UiWrap<'_>);
        }

        #[announce::announce(repeater = crate::__repeater)]
        pub trait CarriesValue {
            const M: usize = LEN;
        }

        // Fine: nothing to report.
        #[announce::announce]
        pub struct Absolute<T: crate::inner::UiBase>(pub T, pub crate::inner::UiLocal);
    }
}

// A const generic of a type that is no primitive, even an absolute alias, is carried by no
// repeater. The type that uses it is no entry: it is an error of type-leak, in the table, and the
// definitions compile (`leak_at_the_consumer` reports it where a callback copies the item).
#[subcrate(::announce)]
pub mod leak_unsupported {
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        pub struct Arr<const N: usize>(pub [u8; N]);
        pub struct LocalL<'a>(pub &'a u8);
    }
    use inner::{Arr, LocalL};

    pub type Idx = usize;

    // A relative type that uses a const generic must have a primitive type: an
    // alias (even an absolute one) cannot be encoded in the repeater's slots.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct AliasConst<const N: crate::Idx>(pub Arr<N>);

    // A const generic of an alias that no carried type uses is fine.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct AliasConstUnused<const N: crate::Idx>(pub [u8; N], pub LocalL<'static>);

    // `bool`, `char`, `u8`.. and `usize` const generics are all fine.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct Primitive<const B: bool, const C: char>(pub inner::Arr<3>, pub [bool; 1]);

    // A `for<..>` that holds a relative type is fine too: the impl declares the lifetime.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct Hr {
        pub f: for<'b> fn(LocalL<'b>) -> u8,
    }
}

#[subcrate(
    ::announce,
    should_error = "announce: `Local` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "Local",
    should_error = "announce: `Option<Local>` is relative to this crate, so it may not resolve where a callback copies the item, and a type alias takes no `repeater`: write it with an absolute path",
    should_spanned = "Option<Local>",
    should_error = "announce: `Vec<u8>` is relative to this crate, so it may not resolve where a callback copies the item, and a type alias takes no `repeater`: write it with an absolute path",
    should_spanned = "Vec<u8>",
    should_error = "aborting due to 3 previous errors\n"
)]
pub mod repeater_required {
    mod m {
        pub struct Local;
    }
    use m::Local;

    // `Local` does not resolve outside this crate, so `repeater = ..` is required.
    #[announce::announce]
    pub struct NeedsRepeater {
        pub a: Local,
        pub b: ::std::vec::Vec<u8>, // absolute std path: fine
        pub c: crate::m::Local,     // absolute: fine
    }

    // Type aliases are not a type-leak target: the right-hand side must be absolute.
    #[announce::announce]
    pub type Rel = Option<Local>;

    #[announce::announce]
    pub type Abs = ::core::option::Option<crate::m::Local>;

    // Std prelude names count as relative.
    #[announce::announce]
    pub type Prelude = Vec<u8>;
}

// A `mock` is not emitted, so a `repeater` cannot carry a type that names `Self`: the impl of that
// entry is for the item, or writes its type for `Self`, and the item is not there. It is an error
// at the definition, at each such type (once for the same text), for a `pub` struct, a struct that
// is not `pub`, an enum and a trait. The types that need no `Self` are carried as for any item
// (`Fine*`), and so is an absolute type that names `Self`, which is no entry.
#[subcrate(
    ::announce,
    should_error = "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is not emitted: write this type with an absolute path: `UiOne<Self>`",
    should_spanned = "UiOne<Self>",
    should_error = "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is not emitted: write this type with an absolute path: `UiTwo<Self>`",
    should_spanned = "UiTwo<Self>",
    should_error = "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is not emitted: write this type with an absolute path: `UiThree<Self>`",
    should_spanned = "UiThree<Self>",
    should_error = "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is not emitted: write this type with an absolute path: `UiFour<Self>`",
    should_spanned = "UiFour<Self>",
    should_error = "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is not emitted: write this type with an absolute path: `UiFive<Self::Out>`",
    should_spanned = "UiFive<Self::Out>",
    should_error = "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is not emitted: write this type with an absolute path: `UiSix<Self>`",
    should_spanned = "UiSix<Self>",
    should_error = "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is not emitted: write this type with an absolute path: `UiSeven<Self>`",
    should_spanned = "UiSeven<Self>",
    // `PubStruct`, `PrivStruct`, `Choice`, `Trait` and `Assoc` 1 each, `Two` 2.
    should_error = "aborting due to 7 previous errors\n"
)]
pub mod mock_self {
    ::announce::define_repeater!(crate::__repeater);
    pub mod inner {
        pub struct UiLocal;
        pub struct UiOne<T: ?Sized>(pub ::core::marker::PhantomData<*const T>);
        pub struct UiTwo<T: ?Sized>(pub ::core::marker::PhantomData<*const T>);
        pub struct UiThree<T: ?Sized>(pub ::core::marker::PhantomData<*const T>);
        pub struct UiFour<T: ?Sized>(pub ::core::marker::PhantomData<*const T>);
        pub struct UiFive<T: ?Sized>(pub ::core::marker::PhantomData<*const T>);
        pub struct UiSix<T: ?Sized>(pub ::core::marker::PhantomData<*const T>);
        pub struct UiSeven<T: ?Sized>(pub ::core::marker::PhantomData<*const T>);
    }

    mod d {
        // The mocks that fail are not compiled: the names are not used.
        #[allow(unused_imports)]
        use super::inner::{UiFive, UiFour, UiLocal, UiOne, UiSeven, UiSix, UiThree, UiTwo};

        // The impl is for `()`, and writes the type of the item for `Self`.
        #[announce::announce(mock = ::core::option::Option, repeater = crate::__repeater)]
        pub struct PubStruct {
            pub a: UiOne<Self>,
        }

        // The impl is for the item itself.
        #[announce::announce(mock = ::core::option::Option, repeater = crate::__repeater)]
        struct PrivStruct {
            a: UiTwo<Self>,
        }

        #[announce::announce(mock = ::core::option::Option, repeater = crate::__repeater)]
        pub enum Choice {
            A(UiThree<Self>),
            B,
        }

        // The impl is for any implementor of the trait.
        #[announce::announce(mock = ::core::iter::Iterator, repeater = crate::__repeater)]
        pub trait Trait {
            fn w(&self) -> UiFour<Self>;
        }

        #[announce::announce(mock = ::core::iter::Iterator, repeater = crate::__repeater)]
        pub trait Assoc {
            type Out;
            fn w(&self) -> UiFive<Self::Out>;
        }

        // One error for each type that names `Self` (`UiSix<Self>` once), not for `UiLocal` and
        // `UiOne<u8>`, which need no `Self`.
        #[announce::announce(mock = ::core::option::Option, repeater = crate::__repeater)]
        pub struct Two {
            pub a: UiLocal,
            pub b: UiSix<Self>,
            pub c: UiOne<u8>,
            pub d: UiSeven<Self>,
            pub e: UiSix<Self>,
        }

        // Fine: the entries need no `Self` (the impls are for `()`), or there is none.
        #[announce::announce(mock = ::core::option::Option, repeater = crate::__repeater)]
        pub struct FineStruct<T> {
            pub a: UiLocal,
            pub b: UiOne<T>,
        }

        #[announce::announce(mock = ::core::iter::Iterator, repeater = crate::__repeater)]
        pub trait FineTrait {
            type Out;
            fn w(&self) -> UiLocal;
            fn x(&self) -> ::core::option::Option<Self::Out>;
        }

        // An absolute type that names `Self` is no entry.
        #[announce::announce(mock = ::core::option::Option, repeater = crate::__repeater)]
        pub struct FineAbsolute {
            pub a: crate::inner::UiOne<Self>,
        }

        // Without `Self`, and without a `mock`: the same as before.
        #[announce::announce(repeater = crate::__repeater)]
        pub struct NotAMock {
            pub a: UiOne<Self>,
        }
    }
}

#[subcrate(
    ::announce,
    should_error = "`repeater` must be a module of this crate defined by define_repeater!",
    should_spanned = "::core::marker::PhantomData",
    should_error = "announce: `[u8; N]` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "[u8; N]",
    // `NonLocal` is still emitted after the error in its options, so the import is used.
    should_error = "aborting due to 2 previous errors\n"
)]
pub mod audit3_errors {
    pub mod inner {
        pub struct Local;
    }
    use inner::Local;
    pub const N: usize = 3;

    // The repeater must be a module of this crate (`crate::..`).
    #[announce::announce(repeater = ::core::marker::PhantomData)]
    pub struct NonLocal(pub Local);

    // A relative array length makes the type relative: it needs a repeater or an absolute path.
    #[announce::announce]
    pub struct RelLen(pub [u8; N]);
}

// A std prelude name around `Self::Out`. The names of the prelude are relative
// paths here, so `Option<Self::Out>` is a relative type that names `Self`: without a repeater
// the item needs one (the error is at the type), with one it is carried (its impl is for any
// implementor of the trait). The ways out are to accept prelude names, or to write the absolute
// path.
#[subcrate(
    ::announce,
    should_error = "announce: `Option<Self::Out>` is relative to this crate, so it may not resolve where a callback copies the item: write it with an absolute path, or add `repeater = crate::__repeater` to the `#[announce]` (define the module with `announce::define_repeater!(crate::__repeater)`)",
    should_spanned = "Option<Self::Out>",
    // Only `Plain`.
    should_error = "aborting due to 1 previous error\n"
)]
pub mod prelude_assoc {
    ::announce::define_repeater!(crate::__repeater);

    #[announce::announce]
    pub trait Plain {
        type Out;
        fn f(&self) -> Option<Self::Out>;
    }

    #[announce::announce(repeater = crate::__repeater)]
    pub trait WithRepeater {
        type Out;
        fn f(&self) -> Option<Self::Out>;
    }

    // The ways out: accept prelude names, or write the absolute path.
    #[announce::announce(allow_std_prelude = true)]
    pub trait Allowed {
        type Out;
        fn f(&self) -> Option<Self::Out>;
    }

    #[announce::announce]
    pub trait Absolute {
        type Out;
        fn f(&self) -> ::core::option::Option<Self::Out>;
    }
}

// A name alone in generic arguments may be a type or a const, and type-leak cannot tell. Where it
// cannot leak the type that holds the name (a trait bound), announce vouches that it is a type
// (`Rules::bare_types`): a type like `Local` is an entry, and the impl of the repeater carries
// it. A const written alone is leaked as a type too, which rustc rejects at the impl in the
// defining crate (E0573), at the name. Write the const in braces, `{ LEN }`, or with an absolute
// path. Without the vouching `Local` would be no entry, and the bound an error for the consumer.
#[subcrate(
    ::announce,
    should_error = "cannot find type `LEN` in this scope",
    should_spanned = "LEN",
    should_error = "aborting due to 1 previous error\n"
)]
pub mod bare_const_in_a_bound {
    ::announce::define_repeater!(crate::__repeater);

    pub const LEN: usize = 3;
    pub struct Local;
    pub trait Take<T> {}
    pub trait Size<const N: usize> {}

    // A type alone is an entry: fine.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct Type<T: crate::Take<Local>>(pub T);

    // A const in braces, or the other kinds of path, is no bare name: fine.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct Braced<T: crate::Size<{ LEN }>>(pub T);

    // A const alone: E0573.
    #[announce::announce(repeater = crate::__repeater)]
    pub struct Alone<T: crate::Size<LEN>>(pub T);
}

// A `Self` next to an elided lifetime that a path hides compiles as written, and callbacks
// without a `repeater` copy `Self` as written: no error at the definition. Only a copy that
// writes the item's type for `Self` (`Visitor::with_self`, with a `repeater`) adds a lifetime to
// the inputs (E0106); type-leak's error for that is in the table.
#[subcrate(::announce)]
pub mod self_beside_an_elided_output {
    #[announce::announce]
    pub struct ByRef<'a, T>(pub T, pub &'a u8)
    where
        T: ::core::ops::Fn(&u8, Self) -> ::core::cell::Ref<u8>;

    #[announce::announce]
    pub struct ByIter<'a, T>(pub T, pub &'a u8)
    where
        T: ::core::ops::Fn(::core::slice::Iter<u8>, Self) -> &u8;
}
