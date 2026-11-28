//! Checks: what runs where an item is announced, and the query that they answer with the
//! attribute names they own: `announce::check`.
//!
//! - Run a check: [`check()`] is the body of a `#[proc_macro]` check. It answers the query
//!   that `#[announce]` sends and parses the check's own input, [`CheckInput`].
//! - By hand: [`CheckCall`] is what a check receives, [`Query`] is the query, and
//!   [`Query::answer`] answers it.
//! - Attributes: [`OwnedAttrs`](crate::format::OwnedAttrs), in [`announce::format`](crate::format),
//!   is the set of attribute names that a check owns. It finds and removes them in an item.
//! - Announced or not: [`check_type`] and [`check_trait`] write the `announce::Announce` bound
//!   that a consumer puts next to a trampoline call, to get a clear error when the callee was
//!   not announced.
//!
//! A check can own attribute names (`#[my_lib(skip)]`): see
//! [`OwnedAttrs`](crate::format::OwnedAttrs) for what they are and what they match. What the
//! definer writes and gets is described in [`#[announce]`][announce-checks]. This page has the
//! protocol between `#[announce]` and the checks, called the *query*, and how to write a check.
//!
//! # The query
//!
//! `#[announce(a::check, b::check)]` does not emit the item at once. It calls the
//! first check with a list of the calls to make. The list is headed by the macro
//! being called, like the continuation lists of trampolines. It holds the checks in
//! the order written, and ends with a hidden macro of `announce`, `finish!`:
//!
//! ```text
//! a::check! { @announce_format "2" @__announce_attrs [ a::check!, b::check!, ::announce::__private::finish! ] { STATE } }
//! ```
//!
//! Like every call that announce makes, it starts with the format prefix
//! `@announce_format "2"` ([the wire format](crate::format)).
//! `STATE` is opaque to the checks. A check *answers* by dropping its own element
//! (the head) and calling the next element with the rest of the list, which is now
//! headed by the macro that is called. `STATE` is unchanged, followed by one
//! `attrs(name, ..)` group if the check owns names:
//!
//! ```text
//! b::check! { @announce_format "2" @__announce_attrs [ b::check!, ::announce::__private::finish! ] { STATE attrs(my_lib) } }
//! ::announce::__private::finish! { @announce_format "2" @__announce_attrs [ ::announce::__private::finish! ] { STATE attrs(my_lib) } }
//! ```
//!
//! A check that forwards the query writes the prefix again, as above
//! ([`Query::answer`] does). The parsers of announce, and `finish!`, also take a query
//! without the prefix, as a check written by hand may forward it; another version
//! (`@announce_format "1"`) is an error that names both versions.
//!
//! `finish!` reads the names, rejects a reserved one (a name that rustc, a standard tool or
//! announce uses), and expands to what `#[announce]` expands to without checks, except that
//! the item it emits has no attribute of the owned names. The `META` of the trampoline lists
//! the names in one element, `attrs(my_lib, other)`
//! ([`OwnedAttrs`](crate::format::OwnedAttrs)).
//!
//! **Every check must answer**, also one that owns no attributes. A check that does
//! not answer stops the chain: the item is not emitted, and rustc reports the call of
//! that check. A `macro_rules!` check says "no rules expected the token `@`" (when it
//! has no arm for the query, or no arm for the prefix `@announce_format "2"`). A
//! proc-macro check that parses [`CheckInput`] by hand says that
//! it did not answer.
//!
//! A list that does not fit is an error where it is noticed:
//!
//! * a check answers a list that is empty, or has nothing after its head (an earlier
//!   check forwarded too little; `finish!` must end the list);
//! * `finish!` receives anything but `[ finish! ]`: an empty list, or "elements left
//!   in its list" (a check forwarded its head or more);
//! * a check forwards its list without dropping its head, so it calls itself again
//!   without end: rustc stops it at the recursion limit.
//!
//! Listing a check twice, `#[announce(a::check, a::check)]`, is not an error: the
//! list is `[a!, a!, finish!]`.
//!
//! # Writing a check
//!
//! A proc-macro check calls [`check()`] with its input. The function
//! answers the query with the names the check owns (identifiers). It parses the check's own input,
//! `(ARGS), ITEM` ([`CheckInput`]), and runs a closure on it.
//! (By hand, parse a [`CheckCall`] and answer its [`Query`] with [`Query::answer`].)
//!
//! In a proc-macro crate this is a `#[proc_macro]` function. The example is run as a
//! doctest, which cannot define a proc macro: it has no attribute, and `proc_macro`
//! stands for `proc_macro2`.
//!
//! ```
//! # use announce_core as announce;
//! # use proc_macro2 as proc_macro;
//! pub fn my_check(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
//!     let attributes = [syn::parse_quote!(my_lib), syn::parse_quote!(other)];
//!     announce::check::check(input.into(), &attributes, |c| {
//!         for attr in c.owned_attributes() { /* validate */ }
//!         Ok(proc_macro2::TokenStream::new())
//!     })
//!     .into()
//! }
//! #
//! # // The query is answered with the names, and the check itself runs on its input.
//! # let out = my_check(syn::parse_quote! { @__announce_attrs [ me!, next! ] { st } });
//! # assert!(out.to_string().contains("attrs (my_lib , other)"), "{}", out);
//! # assert!(my_check(syn::parse_quote! { (), struct S; }).is_empty());
//! ```
//!
//! A `macro_rules!` check has one more arm. It skips its own head, forwards `STATE`
//! and adds the names (leave out `attrs(..)` when the check owns none). The paths of
//! the head and of the next element are matched as in the arms of a trampoline, so
//! `crate::`, `$crate::` and `::a::b` work in both:
//!
//! ```text
//! macro_rules! my_check {
//!     (@announce_format "2" @__announce_attrs [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] { $($state:tt)* }) => {
//!         $($np)? $(:: $ns)* ! { @announce_format "2" @__announce_attrs [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] { $($state)* attrs(my_lib, other) } }
//!     };
//!     (@announce_format "2" ($($args:tt)*), $($item:tt)*) => { /* the check itself */ };
//! }
//! ```
//!
//! Both arms start with the prefix, because announce writes it in every call to a
//! check. (A check that should also be callable by hand writes `$(@announce_format "2")?`
//! instead.)
//!
//! The arm matches the head only to skip it (`$hp` and `$hs` are not used). A check
//! that wants to see its own path in the head can write that path in the pattern
//! instead (`[ crate::my_check ! , ..`).
//!
//! The check itself runs as `my_check! { @announce_format "2" (ARGS), ITEM }`. `ITEM`
//! has the owned attributes, with `#[cfg]` and `#[cfg_attr]` evaluated. The check
//! validates them and returns a `compile_error!` at the offending attribute.
//!
//! [announce-checks]: https://docs.rs/announce/latest/announce/attr.announce.html#checks-and-attributes-of-your-own

// `finish` is `pub(crate)`, not private: the hidden root re-exports `finish` and `try_finish`.
mod announced;
mod attrs;
pub(crate) mod finish;
mod run;

pub use announced::{check_trait, check_type};
pub use attrs::{CheckCall, Query};
pub use run::{check, CheckInput};
