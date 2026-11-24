//! Uses announce only as `ann` (renamed in Cargo.toml).

pub mod inner {
    pub struct Local(pub u8);
}

#[ann::announce]
pub struct Plain {
    pub a: u8,
}

/// The `Announce` impl and the capture derive must resolve through `::ann`.
#[ann::announce]
pub trait Marked {
    fn f(&self) -> u8;
}

ann::define_repeater!(crate::__repeater);
use inner::Local;

#[ann::announce(repeater = crate::__repeater, meta = info(1))]
pub struct WithRepeater<T>(pub T, pub Local);

pub trait Base {}

/// A relative trait path is an error of type-leak in the table: the item gets a marker, which
/// names the repeater only.
#[ann::announce(repeater = crate::__repeater)]
pub struct WithError<T: Base> {
    pub a: T,
}

#[ann::announce(crate = ::ann, repeater = crate::__repeater)]
pub struct WithErrorExplicit<T: Base> {
    pub a: T,
}

#[ann::announce(mock = crate::Marked)]
pub trait MarkedMock {
    fn f(&self) -> u8;
}

/// `crate = path` names the (renamed) dependency explicitly.
#[ann::announce(crate = ::ann)]
pub struct Explicit {
    pub a: u8,
}

#[ann::announce(crate = ::ann)]
pub trait ExplicitTrait {
    fn f(&self) -> u8;
}

/// With a derive of another trait, the item goes through the runner, which names the
/// renamed dependency (`::ann::__private::__announce_runner`).
#[ann::announce(crate = ::ann, meta = info(2))]
#[derive(Debug)]
pub struct ExplicitWithDerive {
    pub a: u8,
}

/// The same without `crate = ..`: the path is read from `Cargo.toml`.
#[ann::announce(meta = info(3))]
#[derive(Debug)]
pub struct RenamedWithDerive {
    pub a: u8,
}

/// The option wins over the name read from `Cargo.toml`: the `Announce` impl
/// names this module's trait, not `ann::Announce`.
pub mod spy {
    pub use ::ann::__private;
    pub trait Announce {}
}

#[ann::announce(crate = crate::spy)]
pub struct ViaSpy;

/// A check that owns an attribute: the query ends at `finish!`, which is reached
/// through the renamed dependency (`::ann::__private::finish!`).
macro_rules! rename_check {
    (@announce_format "1" @__announce_attrs [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] { $($state:tt)* }) => {
        $($np)? $(:: $ns)* ! { @announce_format "1" @__announce_attrs [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] { $($state)* attrs(renamed_attr) } }
    };
    (@announce_format "1" ($($args:tt)*), $($item:tt)*) => {};
}

#[ann::announce(rename_check)]
pub struct WithCheck {
    #[renamed_attr(x)]
    pub a: u8,
}

#[ann::announce(crate = ::ann, rename_check)]
pub struct WithCheckExplicit {
    #[renamed_attr]
    pub a: u8,
}

/// A type of a fragment (a group without delimiters, which acts like parentheses) in an item that
/// the runner emits (a second `#[announce]` is an attribute that can expand): it is passed on by
/// `::ann::__private::__announce_splice!`.
macro_rules! alias {
    ($n:ident, $t:ty) => {
        #[::ann::announce]
        #[::ann::announce(meta = info(4))]
        pub type $n = &'static $t;
    };
}

alias!(WithGroup, dyn ::core::any::Any + ::core::marker::Send);

/// The same where nothing is in scope: the macro and the path to itself are `$crate` paths.
#[no_implicit_prelude]
pub mod bare {
    alias!(WithGroup, dyn ::core::any::Any + ::core::marker::Send);
}
