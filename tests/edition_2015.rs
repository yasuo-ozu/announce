//! A defining crate on edition 2015 (cargo uses it when `Cargo.toml` has no `edition`).
//!
//! The definition emits type-leak's check that its module does not shadow a primitive name that a
//! callback copies as written. The check names `::core::primitive::`, which rustc reads by the
//! edition of the span of its tokens: a path from the crate root in 2015, where `core` is no
//! crate. type-leak writes that path at the call site (the proc-macro crate is on 2021), so an
//! item with a primitive type compiles. Without that, `pub a: u8` was E0433 "cannot find `core`
//! in the crate root", and the crate needed an `extern crate core;` of its own.
//!
//! Not fixed by this: an absolute `::Pt` in a 2015 item means the crate's own `Pt`, and a callback
//! in another crate copies it as written (use `crate::Pt`).

use subcrate::subcrate;

#[subcrate(::announce, edition = "2015")]
pub mod definer_2015 {
    // No `extern crate core;` and no `extern crate announce;`.
    #[announce::announce]
    pub struct Prim {
        pub a: u8,
        pub b: &'static str,
        pub c: [u32; 4],
    }

    #[announce::announce]
    pub trait Tr {
        fn f(&self, x: i64) -> bool;
    }

    #[announce::announce]
    pub enum E {
        A(char),
        B { x: f64 },
    }
}

macro_rules! reemit {
    ($(@announce_format "1")? [$($l:tt)*] $($p:ident)? $(:: $s:ident)* ! => [$($m:tt)*] { $($item:tt)* }) => {
        $($item)*
    };
}

mod copies {
    ::definer_2015::Prim! { [::definer_2015::Prim!, reemit!] }
    ::definer_2015::Tr! { [::definer_2015::Tr!, reemit!] }
    ::definer_2015::E! { [::definer_2015::E!, reemit!] }
}

#[test]
fn an_item_of_a_2015_crate_with_primitives_is_announced_and_copied() {
    let p = copies::Prim {
        a: 1,
        b: "x",
        c: [0; 4],
    };
    assert_eq!((p.a, p.b, p.c.len()), (1, "x", 4));
    struct T;
    impl copies::Tr for T {
        fn f(&self, x: i64) -> bool {
            x > 0
        }
    }
    use copies::Tr;
    assert!(T.f(1));
    assert!(matches!(copies::E::A('c'), copies::E::A(_)));
    assert!(matches!(copies::E::B { x: 1.0 }, copies::E::B { .. }));
}
