//! Functions that do what `#[announce(..)]` does, for proc macros that build items.
//!
//! This module is for the authors of proc-macro libraries. Your macro may build or rewrite an
//! item and want to announce it. To *announce* an item is to put a *trampoline* next to it: a
//! `macro_rules!` that sends the item to a *callback* macro (see
//! [`#[announce]`](macro@crate::announce)). You do not need to emit the attribute
//! `#[announce(..)]` for this. Call [`announce`] on the tokens of the item, and return the
//! result. The result is exactly what the attribute produces.
//!
//! This module needs the feature `proc-macro-api` of `announce`. It is on by default.
//! `default-features = false` leaves it out, for `no_std` definitions.
//!
//! # Example
//!
//! ```toml
//! # Cargo.toml of the library's proc-macro crate
//! announce = "0.2"
//! ```
//!
//! In a proc-macro crate, this is a `#[proc_macro_attribute]` function. A doctest cannot define a
//! proc macro, so the example is only compiled.
//!
//! ```
//! # extern crate proc_macro;
//! # use proc_macro::TokenStream;
//! # use template_quote as quote;
//! # fn rewrite(item: proc_macro2::TokenStream) -> proc_macro2::TokenStream { item }
//! pub fn my_attr(attr: TokenStream, item: TokenStream) -> TokenStream {
//!     // Parse and rewrite the item ...
//!     let item: proc_macro2::TokenStream = rewrite(item.into());
//!
//!     // ... then announce it, with the options of `#[announce(..)]`.
//!     let mut opts: announce::machinery::Options = syn::parse(attr).unwrap();
//!     opts.announce = Some(syn::parse_quote!(::my_lib::announce));
//!     announce::machinery::announce(quote::ToTokens::to_token_stream(&opts), item).into()
//! }
//! ```
//!
//! The options are those of the [`#[announce]`](macro@crate::announce#options) attribute.
//!
//! A derive macro cannot call [`announce`], because a derive cannot change its item. Ask your
//! users to write `#[announce]`, or make an attribute macro.
//!
//! # The path to the `announce` crate
//!
//! The generated code names the `announce` crate in two places: in the hidden derive and
//! attribute that capture the item (`announce::__private`), and in the
//! [`Announce`](crate::Announce) impl. That path is the option `announce = ..`
//! ([`Options::announce()`]).
//!
//! Without the option, the path is `::announce`. The crate that uses your macro reaches it only
//! if it depends on `announce` under that name. `Cargo.toml` is not read, so a renamed
//! dependency is not found.
//!
//! If the users of your library do not depend on `announce`, pass the option with a path that
//! they can reach:
//!
//! 1. Re-export the crate in your library, next to the re-export of your macros:
//!    `#[doc(hidden)] pub use announce;`.
//! 2. Pass `announce = ::my_lib::announce` in your macro.
//!
//! If the users do depend on `announce` under that name, you need nothing. With several
//! announcements on one item, the option goes on the first one to expand, or on every one: see
//! [Several announcements on one item](macro@crate::announce#several-announcements-on-one-item).
//!
//! # Output
//!
//! The output is the output of the attribute, token for token.
//!
//! If the item has no other outer attribute, nothing can expand after the attribute. The output
//! then has two parts:
//!
//! - The item as given. It is left out with `emit_item = false` or `mock`.
//! - A hidden `#[derive]` on a dummy enum. The enum carries the item, and the derive emits the
//!   trampoline.
//!
//! The derive runs after rustc has evaluated the `#[cfg]` attributes in the item. This happens
//! in the crate that expands your macro. So the item may hold `#[cfg]` attributes, and your macro
//! must be expanded in item position.
//!
//! ```
//! use announce::machinery::announce;
//! use proc_macro2::TokenStream;
//!
//! let attr: TokenStream = "announce = ::my_lib::announce, macro_name = Hello".parse().unwrap();
//! let item: TokenStream = "pub struct S { pub a: u8 }".parse().unwrap();
//! let out = announce(attr, item).to_string();
//! assert!(out.contains(":: my_lib :: announce :: __private :: Capture"));
//! ```
//!
//! # Several announcements
//!
//! If the item has other outer attributes, [`announce`] works as the attribute does. The output
//! has two parts:
//!
//! - The item, with a hidden attribute `#[<crate path>::__private::__announce_runner(..)]` as its
//!   last attribute. This is the *runner*. It holds the options and the version of their
//!   encoding. It expands after everything else on the item, and then it makes the trampoline.
//! - After the item, a *sentinel*. This is an item that fails at the definition if the runner
//!   never runs. For example, a macro below the announcement may return the item without its
//!   attributes.
//!
//! If the item has a runner already, because another announcement was expanded first, the options
//! are merged into it, and there is no sentinel.
//!
//! The output of a macro that calls [`announce`] must be an item (or items) that the compiler
//! expands, so that the runner is expanded. An announcement with `mock` or `emit_item = false`
//! goes the same way: the runner drops the item. See [Several announcements on one
//! item](macro@crate::announce#several-announcements-on-one-item).
//!
//! ```
//! use announce::machinery::announce;
//! use proc_macro2::TokenStream;
//!
//! let attr: TokenStream = "announce = ::my_lib::announce, meta = my_lib::info".parse().unwrap();
//! let item: TokenStream = "#[derive(Debug)] pub struct S;".parse().unwrap();
//! let out = announce(attr, item).to_string();
//! assert!(out.contains("__private ::__announce_runner"));
//! assert!(out.contains("__announce_format_version = \"2\""));
//! assert!(out.contains("__announce_sentinel = \"impl\""));
//! assert!(out.contains("__AnnounceSentinel"));
//! assert!(!out.contains("Capture"));
//! ```
//!
//! # Checks
//!
//! The options can name checks, such as `my_lib::check`. A check is a macro that runs where the
//! item is defined. Then the output is not the one above yet. It is a call of the first check,
//! with the *query*. The query asks each check which attribute names it owns, and each check
//! runs, once, on the item as it is in the query (as written: the `#[cfg]` inside it is not
//! evaluated yet).
//! It is an `announce::format::Input` with one entry, the item. The protocol is in
//! [`announce::check`][check].
//!
//! The last element of the query's list is `<crate path>::__private::finish!`, a hidden macro of
//! the `announce` crate. The path in `announce = ..` must reach it. A path through your
//! re-export of `announce` does. `finish!` expands to the output above, without the attributes
//! that the checks own. Your library never calls it.
//!
//! ```
//! use announce::machinery::announce;
//! use proc_macro2::TokenStream;
//!
//! let attr: TokenStream = "announce = ::my_lib::announce, ::my_lib::check".parse().unwrap();
//! let item: TokenStream = "pub struct S { #[my_lib(skip)] pub a: u8 }".parse().unwrap();
//! let out = announce(attr, item).to_string();
//! assert!(out.starts_with(":: my_lib :: check ! { @ announce_format \"2\" ["));
//! // The list starts with the macro that is called, and ends with `finish!`.
//! assert!(out.contains("[:: my_lib :: check ! , :: my_lib :: announce :: __private :: finish !]"));
//! ```
//!
//! # The repeater module
//!
//! A *repeater* is a module that lets an announced item use types that do not resolve in other
//! crates. See [Type context](macro@crate::announce#type-context).
//!
//! [`define_repeater`] does what [`announce::define_repeater!`](macro@crate::define_repeater)
//! does. It takes the path of the module, such as `crate::__repeater`, and gives the module. Use
//! it in a library whose own macro defines the repeater module in the crates of its users.
//!
//! - It needs Rust 1.59 where it is expanded.
//! - The path must be the module where the output is expanded. The output checks it, and a wrong
//!   path is a compile error at the call.
//!
//! # Errors
//!
//! [`announce`] returns an error as a `compile_error!` invocation in the tokens. A proc macro can
//! return it as it is. [`try_announce`] returns the `syn::Error` instead. Use it to combine the
//! error with others, or to report it with another span. The API uses the types of `proc-macro2`
//! 1 and `syn` 2.
//!
//! On an error in the options, [`announce`] still announces the item with the options that could
//! be read, after the `compile_error!`: its uses compile, and the errors of the options are the
//! only ones (see its docs for what it does not recover from). [`try_announce`] returns the error
//! and nothing else.
//!
//! Errors in the item itself are reported later, where the generated code expands (the derive, or
//! the runner), as they are for the attribute. Without a `repeater`, these are:
//!
//! - a relative type (a type that depends on where it is written);
//! - every error of [type-leak](https://docs.rs/type-leak), the library that analyses the types
//!   of the item.
//!
//! Each error points at its tokens in the item that you gave, so keep the spans of the item. With
//! a `repeater`, the errors of type-leak go to the `type_leak(..)` element of `META` instead. See
//! [Type context](macro@crate::announce#type-context).
//!
//! [check]: crate::check
pub use announce_core::{
    announce, define_repeater, try_announce, try_define_repeater, Check, Layout, Options,
};
