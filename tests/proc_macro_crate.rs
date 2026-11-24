//! `#[announce]` on a `pub` item inside a proc-macro crate. Rustc does not let such a crate
//! export a `macro_rules!` (`#[macro_export]`: "cannot export macro_rules! macros from a
//! `proc-macro` crate type currently"), and a proc-macro crate can export only its
//! `#[proc_macro*]` functions, so an item with a `pub` is always in a private module and its
//! trampoline is of use in the crate only. There the trampoline is `pub(crate)`.
//!
//! `macros` is the proc-macro crate. It announces `pub` items in a private module, calls the
//! trampolines of them in the crate itself, and puts what the callback got in constants that
//! its proc macros return. The crate does not build if the trampoline of a `pub` item is
//! exported (that is, with `cfg(proc_macro)` ignored). Derive libraries are such crates.

use subcrate::subcrate;

#[subcrate(proc_macro, ::announce, ::syn, ::proc_macro2, ::template_quote)]
pub mod macros {
    use proc_macro::TokenStream;

    /// A callback that holds the item as a string in the constant `$name`.
    macro_rules! capture {
        (@announce_format "1" [$($l:tt)*] $($k:ident)::+ ! => [$($m:tt)*] { $($item:tt)* } $name:ident) => {
            const $name: &str = stringify!($($item)*);
        };
    }

    #[allow(dead_code)]
    mod model {
        #[announce::announce]
        pub struct Config {
            pub name: u8,
        }

        // A derive library names a trampoline apart from the derive of the same name.
        #[announce::announce(macro_name = KindInfo)]
        pub enum Kind {
            A,
            B(u8),
        }

        // A `pub` item of a nested module, in the module where it is called.
        pub mod nested {
            #[announce::announce]
            pub trait Visit {
                fn visit(&self);
            }

            pub(crate) fn call() -> &'static str {
                Visit! { [Visit!, capture!] NESTED }
                NESTED
            }
        }
    }

    // Calls from the crate root (`model::Config!` is a path to the re-export), with callbacks
    // that emit what a proc macro below uses.
    model::Config! { [model::Config!, capture!] CONFIG }
    model::KindInfo! { [model::KindInfo!, capture!] KIND }

    #[proc_macro]
    pub fn config(_: TokenStream) -> TokenStream {
        format!("{:?}", CONFIG).parse().unwrap()
    }

    #[proc_macro]
    pub fn kind(_: TokenStream) -> TokenStream {
        format!("{:?}", KIND).parse().unwrap()
    }

    #[proc_macro]
    pub fn nested(_: TokenStream) -> TokenStream {
        format!("{:?}", model::nested::call()).parse().unwrap()
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect()
}

#[test]
fn a_pub_item_of_a_proc_macro_crate_is_announced_in_the_crate() {
    assert_eq!(squash(macros::config!()), "pubstructConfig{pubname:u8,}");
    assert_eq!(squash(macros::kind!()), "pubenumKind{A,B(u8),}");
}

#[test]
fn the_nested_module_of_a_proc_macro_crate_calls_its_trampoline() {
    assert_eq!(squash(macros::nested!()), "pubtraitVisit{fnvisit(&self);}");
}
