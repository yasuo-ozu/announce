//! Tools to write a *check*: a macro that `#[announce]` calls where an item is defined.
//!
//! A check can reject an item. Its `compile_error!` then points at the definition, not at the
//! place where a *callback* (a macro that receives the item) uses it. A check can also *own*
//! attribute names, such as `#[my_lib(skip)]`. The item may then carry attributes with these
//! names.
//!
//! This module is for the authors of checks. A definer uses a check as
//! `#[announce(my_lib::check)]`: see [`#[announce]`][announce-checks] for what the definer writes
//! and gets.
//!
//! Before `#[announce]` emits the item, it sends each check a *query*: which attribute names do
//! you own? **Every check must answer**, also a check that owns no names. [`check()`] answers
//! for you.
//!
//! - [`check()`] is the body of a `#[proc_macro]` check. It answers the query. It also parses
//!   the check's own input, [`CheckInput`].
//! - To do this by hand, use [`CheckCall`]. It is what a check receives: a [`Query`], or the
//!   check's own input. [`Query::answer`] answers a query.
//! - [`OwnedAttrs`](crate::format::OwnedAttrs), in [`announce::format`](crate::format), is a set
//!   of owned attribute names. It finds and removes these attributes in an item. Its docs say
//!   what a name matches.
//! - [`check_type`] and [`check_trait`] have another job. A macro that calls a trampoline (the
//!   `macro_rules!` that `#[announce]` emits) puts the bound `announce::Announce` that they write
//!   next to the call. If the called item was not announced, rustc then gives a clear error.
//!
//! # Writing a check
//!
//! A proc-macro check calls [`check()`] with its input. The function does three things:
//!
//! - It answers the query with the attribute names that the check owns, as identifiers.
//! - It parses the check's own input, `(ARGS), ITEM` ([`CheckInput`]). `ARGS` is what the
//!   definer writes in `#[announce(my_lib::check(ARGS))]`, and `ITEM` is the item.
//! - It runs a closure on that input. The closure validates the item. It returns the tokens to
//!   emit (usually none), or a `syn::Error`.
//!
//! In a proc-macro crate, this is a `#[proc_macro]` function. A doctest cannot define a proc
//! macro, so this example has no attribute, and `proc_macro` stands for `proc_macro2`.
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
//! # let out = my_check(syn::parse_quote! { @__announce_attrs [ me!, next! ] { st } });
//! # assert!(out.to_string().contains("attrs (my_lib , other)"), "{}", out);
//! # assert!(my_check(syn::parse_quote! { (), struct S; }).is_empty());
//! ```
//!
//! A `macro_rules!` check needs one more arm, for the query. The arm skips the check's own
//! element (the head of the list), forwards `STATE`, and adds the owned names. Leave out
//! `attrs(..)` if the check owns none. The paths of the head and of the next element are matched
//! as in the arms of a trampoline, so `crate::`, `$crate::` and `::a::b` work in both. See
//! [The query](#the-query) for the list and `STATE`.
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
//! - Both arms start with the prefix `@announce_format "2"`, because announce writes it in every
//!   call to a check. A check that should also work when called by hand writes
//!   `$(@announce_format "2")?` instead.
//! - The first arm matches the head only to skip it: `$hp` and `$hs` are not used. A check that
//!   wants to see its own path in the head can write that path in the pattern instead
//!   (`[ crate::my_check ! , ..`).
//! - The check itself runs as `my_check! { @announce_format "2" (ARGS), ITEM }`. `ITEM` has the
//!   owned attributes, with `#[cfg]` and `#[cfg_attr]` evaluated. The check validates them and
//!   returns a `compile_error!` at the offending attribute.
//!
//! # The query
//!
//! The query is the protocol between `#[announce]` and the checks.
//! `#[announce(a::check, b::check)]` does not emit the item at once. It calls the first check
//! with a list of the calls to make. The list works like the list in a [trampoline call][calling]:
//! its first element, the *head*, is the macro that is called now. The list holds the checks in
//! the order written. It ends with a hidden macro of `announce`, `finish!`:
//!
//! ```text
//! a::check! { @announce_format "2" @__announce_attrs [ a::check!, b::check!, ::announce::__private::finish! ] { STATE } }
//! ```
//!
//! The call starts with the format prefix `@announce_format "2"`, like every call that announce
//! makes ([the wire format](crate::format)). `STATE` is opaque: a check never reads it.
//!
//! A check *answers* in three steps:
//!
//! 1. It drops its own element, the head.
//! 2. It calls the next element, which is now the head of the rest of the list.
//! 3. It passes `STATE` unchanged. If the check owns names, one `attrs(name, ..)` group follows
//!    `STATE`.
//!
//! Here `a::check` owns `my_lib`, and `b::check` owns no names. The first call below is the
//! answer of `a::check`, and the second is the answer of `b::check`:
//!
//! ```text
//! b::check! { @announce_format "2" @__announce_attrs [ b::check!, ::announce::__private::finish! ] { STATE attrs(my_lib) } }
//! ::announce::__private::finish! { @announce_format "2" @__announce_attrs [ ::announce::__private::finish! ] { STATE attrs(my_lib) } }
//! ```
//!
//! A check that forwards the query writes the prefix again, as above ([`Query::answer`] does
//! this). The parsers of announce, and `finish!`, also take a query without the prefix, because
//! a check written by hand may forward it without one. Another version, such as
//! `@announce_format "1"`, is an error that names both versions.
//!
//! `finish!` ends the chain. It reads the names and rejects a reserved one (a name that rustc, a
//! standard tool or announce uses). Then it expands to what `#[announce]` expands to without
//! checks. The only difference: the item it emits has no attribute with an owned name. The `META`
//! of the trampoline is the list of extra data that callbacks get next to the item. It has the
//! names in one element, `attrs(my_lib, other)` ([`OwnedAttrs`](crate::format::OwnedAttrs)).
//!
//! ## Every check must answer
//!
//! A check that does not answer stops the chain. The item is not emitted, and rustc reports the
//! call of that check.
//!
//! - A `macro_rules!` check says "no rules expected the token `@`". This happens when it has no
//!   arm for the query, or no arm for the prefix `@announce_format "2"`.
//! - A proc-macro check that parses [`CheckInput`] by hand says that it did not answer.
//!
//! ## Lists that do not fit
//!
//! A list that does not fit is an error where it is noticed:
//!
//! - A check cannot answer, because the list is empty or has nothing after its head. An earlier
//!   check forwarded too little: `finish!` must end the list.
//! - `finish!` gets a list that is not `[ finish! ]`: an empty list, or one with "elements left
//!   in its list". An earlier check forwarded its head, or more.
//! - A check forwards its list without dropping its head. It then calls itself again without
//!   end, and rustc stops it at the recursion limit.
//!
//! Listing a check twice, `#[announce(a::check, a::check)]`, is not an error. The list is
//! `[a!, a!, finish!]`.
//!
//! [announce-checks]: https://docs.rs/announce/latest/announce/attr.announce.html#checks-and-attributes-of-your-own
//! [calling]: https://docs.rs/announce/latest/announce/attr.announce.html#calling-a-trampoline

// `finish` is `pub(crate)`, not private: the hidden root re-exports `finish` and `try_finish`.
mod announced;
mod attrs;
pub(crate) mod finish;
mod run;

pub use announced::{check_trait, check_type};
pub use attrs::{CheckCall, Query};
pub use run::{check, CheckInput};
