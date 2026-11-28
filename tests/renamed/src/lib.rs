//! Uses announce only as `ann` (renamed in Cargo.toml), so every `#[announce]` here says
//! `announce = ::ann`: the default `::announce` is not a crate of this package.

pub mod inner {
    pub struct Local(pub u8);
}

/// The `Announce` impl must resolve through `::ann`.
#[ann::announce(announce = ::ann)]
pub struct Plain {
    pub a: u8,
}

#[ann::announce(announce = ::ann)]
pub trait Marked {
    fn f(&self) -> u8;
}

ann::define_repeater!(crate::__repeater);
use inner::Local;

#[ann::announce(announce = ::ann, repeater = crate::__repeater, meta = info(1))]
pub struct WithRepeater<T>(pub T, pub Local);

pub trait Base {}

/// A relative trait path is an error of type-leak in the table: the item gets a marker, which
/// names the repeater only.
#[ann::announce(announce = ::ann, repeater = crate::__repeater)]
pub struct WithError<T: Base> {
    pub a: T,
}

#[ann::announce(announce = ::ann, mock = crate::Marked)]
pub trait MarkedMock {
    fn f(&self) -> u8;
}

/// With a derive of another trait, the item goes through the runner, which names the
/// renamed dependency (`::ann::__private::__announce_runner`).
#[ann::announce(announce = ::ann, meta = info(2))]
#[derive(Debug)]
pub struct WithDerive {
    pub a: u8,
}

/// The option is a path like any other: the `Announce` impl names this module's trait, not
/// `ann::Announce`.
pub mod spy {
    pub use ::ann::__private;
    pub trait Announce {}
}

#[ann::announce(announce = crate::spy)]
pub struct ViaSpy;

/// A check that owns an attribute: the query ends at `finish!`, which is reached
/// through the renamed dependency (`::ann::__private::finish!`).
macro_rules! rename_check {
    (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
        $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* attrs(renamed_attr), ] { $($item)* } $state }
    };
    (@announce_format "2" ($($args:tt)*), $($item:tt)*) => {};
}

#[ann::announce(announce = ::ann, rename_check)]
pub struct WithCheck {
    #[renamed_attr(x)]
    pub a: u8,
}

/// A type of a fragment (a group without delimiters, which acts like parentheses) in an item that
/// the runner emits (a second `#[announce]` is an attribute that can expand): it is passed on by
/// `::ann::__private::__announce_splice!`.
macro_rules! alias {
    ($n:ident, $t:ty) => {
        #[::ann::announce(announce = ::ann)]
        #[::ann::announce(announce = ::ann, meta = info(4))]
        pub type $n = &'static $t;
    };
}

alias!(WithGroup, dyn ::core::any::Any + ::core::marker::Send);

/// The same where nothing is in scope: the macro and the path to itself are `$crate` paths.
#[no_implicit_prelude]
pub mod bare {
    alias!(WithGroup, dyn ::core::any::Any + ::core::marker::Send);
}
