//! The path of a repeater module. `define_repeater!` takes it, and `#[announce(repeater = ..)]`
//! names it: both write `crate::detail::__repeater` where the module is nested, and `$crate::..`
//! in a `macro_rules!` of a library. The macro of the module, `__detail_repeater_proj!`, is at
//! the root of the defining crate whatever the path of the module. The copy is made in another
//! crate, where nothing of `definer` is in scope.

use subcrate::subcrate;

#[subcrate(::announce)]
pub mod definer {
    pub mod inner {
        pub struct Local(pub u8);
    }

    pub mod detail {
        use super::inner::Local;

        /// What a library's macro does: it names the module and the repeater by `$crate`.
        macro_rules! announce_with_repeater {
            ($repeater:ident) => {
                ::announce::define_repeater!($crate::detail::$repeater);

                #[::announce::announce(repeater = $crate::detail::$repeater)]
                pub struct ViaMacro {
                    pub a: Local,
                }
            };
        }
        announce_with_repeater!(__detail_repeater);

        /// The same, written by hand: a `crate::` path in the attribute.
        #[::announce::announce(repeater = crate::detail::__detail_repeater)]
        pub struct ByHand {
            pub a: Local,
            pub b: ::std::vec::Vec<Local>,
        }
    }
}

mod copy {
    definer::detail::ViaMacro! {
        [definer::detail::ViaMacro!, announce_tests::derive::apply_leak!] VIA_MACRO
    }
    definer::detail::ByHand! {
        [definer::detail::ByHand!, announce_tests::derive::apply_leak!] BY_HAND
    }
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect()
}

#[test]
fn the_meta_names_the_nested_module_through_the_defining_crate() {
    for meta in [copy::VIA_MACRO[0], copy::BY_HAND[0]] {
        assert!(
            norm(meta).starts_with("type_leak(repeater=$crate::detail::__detail_repeater,id="),
            "{}",
            meta
        );
    }
}

#[test]
fn the_copies_reach_the_macro_at_the_root_of_the_defining_crate() {
    // Where `definer` is another crate, the copy holds types that only it can name: each field is
    // a call of the macro of the repeater.
    let a = copy::ViaMacro {
        a: definer::inner::Local(1),
    };
    assert_eq!(a.a.0, 1);
    let b = copy::ByHand {
        a: definer::inner::Local(2),
        b: vec![definer::inner::Local(3)],
    };
    assert_eq!((b.a.0, b.b[0].0), (2, 3));
}
