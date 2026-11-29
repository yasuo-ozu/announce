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
//! you own? **Every check must answer**, also a check that owns no names. [`checker()`] answers
//! for you.
//!
//! - [`checker()`] is the body of a `#[proc_macro]` check. It answers the query. It also parses
//!   the check's own input, [`CheckInput`].
//! - To do this by hand, use [`CheckCall`]. It is what a check receives: the query (an
//!   [`Input`](crate::format::Input)), or the check's own input.
//!   [`Input::answer`](crate::format::Input::answer) answers a query.
//! - [What an owned name matches](#what-an-owned-name-matches) says which attributes of an item a
//!   check owns. [`CheckInput::owned_attributes`] gives them to a check, and
//!   [`Entry::owned_attributes`](crate::format::Entry::owned_attributes) to a callback. [`owns`]
//!   tests one attribute, for both.
//!
//! # Writing a check
//!
//! A proc-macro check calls [`checker()`] with its input. The function does three things:
//!
//! - It answers the query with the attribute names that the check owns, as identifiers.
//! - It parses the check's own input, `(ARGS), ITEM` ([`CheckInput`]). `ARGS` is what the
//!   definer writes in `#[announce(my_lib::check(ARGS))]`, and `ITEM` is the item.
//! - It runs a closure on that input. The closure validates the item. It returns the tokens to
//!   emit (usually none), or a `syn::Error`.
//!
//! ```
//! # use announce_core as announce;
//! # use proc_macro2 as proc_macro;
//! # const _: &str = stringify! {
//! #[proc_macro]
//! # };
//! pub fn my_check(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
//!     let attributes = [syn::parse_quote!(my_lib), syn::parse_quote!(other)];
//!     announce::check::checker(input.into(), &attributes, |c| {
//!         for attr in c.owned_attributes() { /* validate */ }
//!         Ok(proc_macro2::TokenStream::new())
//!     })
//!     .into()
//! }
//! #
//! # let out = my_check(syn::parse_quote! {
//! #     [ me!, next!, ::announce::__private::finish! ] S! => [] { struct S; } { st }
//! # });
//! # assert!(out.to_string().contains("attrs (my_lib , other)"), "{}", out);
//! # assert!(my_check(syn::parse_quote! { (), struct S; }).is_empty());
//! ```
//!
//! A `macro_rules!` check needs one more arm, for the query. The two calls differ in their first
//! token after the prefix: the query starts with `[` (the list), and the check's own input
//! with `(` (its arguments). The query arm skips the check's own element (the head of the list),
//! and forwards the entry with the owned names added to its `META`. Leave out `attrs(..)` if the
//! check owns none. The paths of the head and of the next element are matched as in the arms of a
//! trampoline, so `crate::`, `$crate::` and `::a::b` work in both. See [The query](#the-query)
//! for the list, the entry and `META`.
//!
//! ```text
//! macro_rules! my_check {
//!     (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
//!         $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* attrs(my_lib, other), ] { $($item)* } $state }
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
//! - `$key ! => [ $($meta)* ] { $($item)* }` is the entry, and `$state` is the rest of the query:
//!   forward both as they are. `$($meta)*` is what the earlier checks wrote: it is empty, or ends
//!   with a comma. So the check writes its `attrs(..)` after it, with a comma after its own
//!   element. A check that owns no names writes `[ $($meta)* ]`.
//! - The check itself runs as `my_check! { @announce_format "2" (ARGS), ITEM }`. `ITEM` has the
//!   owned attributes, with `#[cfg]` and `#[cfg_attr]` evaluated. The check validates them and
//!   returns a `compile_error!` at the offending attribute.
//!
//! # What an owned name matches
//!
//! A check owns names, as identifiers: `my_lib`, `other`. An attribute is owned when the first
//! segment of its path is one of the names. An owned name `my_lib` matches `#[my_lib]`,
//! `#[my_lib(..)]`, `#[my_lib = ..]` and `#[my_lib::..]`. A leading `::` has no match:
//! `#[::my_lib::x]` names a crate, and is rustc's business. Neither have `#[my_libs]` and
//! `#[a::my_lib]`.
//!
//! Both outer (`#[..]`) and inner (`#![..]`) attributes match, wherever syn parses attributes in
//! the item: on the item, its fields, variants, generic parameters, trait and impl items, the
//! function parameters and statements of the bodies, and on everything inside an inline `mod`.
//! Attributes inside macro invocations and `macro_rules!` bodies are token trees, which are not
//! looked at.
//!
//! - A check reads the owned attributes with [`CheckInput::owned_attributes`]. [`owns`] tests one
//!   attribute where it is written (`owns(&c.owned_attrs, attr)`; a callback passes
//!   `entry.owned_attrs()`).
//! - A callback reads them with
//!   [`Entry::owned_attributes`](crate::format::Entry::owned_attributes), and gets the item
//!   without them from
//!   [`Entry::item_without_owned_attrs`](crate::format::Entry::item_without_owned_attrs).
//!   `#[announce]` removes the same attributes from the item it emits.
//!
//! ```
//! # use announce_core as announce;
//! use announce::format::Input;
//! // The check owns `my_lib`, so the `META` of the definition has `attrs(my_lib)`.
//! let input: Input = syn::parse_quote! {
//!     [cb!] a::S! => [attrs(my_lib)] {
//!         #[derive(Debug)]
//!         struct S { #[my_lib(skip)] a: u8, #[my_lib::tag = "x"] #[doc = "kept"] b: u8 }
//!     }
//! };
//! let entry = &input.entries[0];
//! assert_eq!(entry.owned_attributes().unwrap().len(), 2);
//! let item = entry.item_without_owned_attrs().unwrap();
//! let out = template_quote::ToTokens::to_token_stream(&item).to_string();
//! assert!(out.contains("derive (Debug)") && out.contains("doc") && !out.contains("my_lib"));
//! ```
//!
//! A name must not be one that rustc, a standard tool or announce uses (`cfg`, `derive`, `doc`,
//! `repr`, `clippy`, `announce`, any `rustc_*` and any `__announce*`): the item would lose an
//! attribute that rustc needs. A reserved name is a `compile_error!` where a check answers the
//! query with it, and where `finish!` reads it.
//!
//! # The query
//!
//! The query is the protocol between `#[announce]` and the checks.
//! `#[announce(a::check, b::check)]` does not emit the item at once. It calls the first check
//! with an ordinary [`Input`](crate::format::Input) ([the wire format](crate::format)): a list of
//! the calls to make, and one entry that holds the item. The list works like the list in a
//! [trampoline call][calling]: its first element, the *head*, is the macro that is called now. The
//! list holds the checks in the order written. It ends with a hidden macro of `announce`,
//! `finish!`:
//!
//! ```text
//! a::check! { @announce_format "2" [ a::check!, b::check!, ::announce::__private::finish! ] S! => [] { ITEM } { STATE } }
//! ```
//!
//! - `@announce_format "2"` is the format prefix, like in every call that announce makes.
//! - `[ .. ]` is the list. A call is the query when the last element of its list is the `finish!`
//!   of announce ([`Input::is_attrs_query`](crate::format::Input::is_attrs_query)).
//! - `S! => [] { ITEM }` is the one entry. `S` is the name of the item, and `ITEM` is the item as
//!   `#[announce]` got it. The `META` of the entry is empty at first: the checks fill it.
//! - `{ STATE }` is the rest of the call. It is opaque: a check never reads it.
//!
//! A check *answers* in three steps, like a transformer:
//!
//! 1. It drops its own element, the head.
//! 2. If it owns names, it adds one element `attrs(name, ..)` to the `META` of the entry, after the
//!    elements that earlier checks added. If it owns no names, it adds nothing.
//! 3. It calls the next element, which is now the head of the rest of the list. The entry and
//!    `{ STATE }` are passed on otherwise unchanged.
//!
//! Here `a::check` owns `my_lib`, and `b::check` owns no names. The first call below is the
//! answer of `a::check`, and the second is the answer of `b::check`:
//!
//! ```text
//! b::check! { @announce_format "2" [ b::check!, ::announce::__private::finish! ] S! => [ attrs(my_lib), ] { ITEM } { STATE } }
//! ::announce::__private::finish! { @announce_format "2" [ ::announce::__private::finish! ] S! => [ attrs(my_lib), ] { ITEM } { STATE } }
//! ```
//!
//! A check that owns names writes a comma after its element, so the `META` of an answer is empty
//! or ends with a comma (a trailing comma is fine in `META`). A `macro_rules!` check can then write
//! its element after the `META` it got, without a separator
//! ([`Input::answer`](crate::format::Input::answer) does the same). A check that forwards the
//! query writes the prefix again, as above. The parsers of announce, and `finish!`, also take a
//! query without the prefix, because a check written by hand may forward it without one. Another
//! version, such as `@announce_format "1"`, is an error that names both versions.
//!
//! `finish!` ends the chain. It reads the names from the `META` of the entry
//! ([`Entry::owned_attrs`](crate::format::Entry::owned_attrs)) and rejects a reserved one (a name
//! that rustc, a standard tool or announce uses). Then it expands to what `#[announce]` expands to
//! without checks. The only difference: the item it emits has no attribute with an owned name.
//! The `META` of the trampoline is the list of extra data that callbacks get next to the item. It
//! has the names in one element, `attrs(my_lib, other)`, whatever the number of checks that owned
//! names.
//!
//! A callback or a transformer that gets the query reports an error: only a check answers it.
//!
//! ## Every check must answer
//!
//! A check that does not answer stops the chain. The item is not emitted, and rustc reports the
//! call of that check.
//!
//! - A `macro_rules!` check says "no rules expected the token `[`" (or `@`). This happens when it
//!   has no arm for the query, or no arm for the prefix `@announce_format "2"`.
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
//! - A check gets a call that is neither its own input nor the query: a list that does not end
//!   with `finish!`. An earlier check dropped the end of its list.
//! - A check forwards its list without dropping its head. It then calls itself again without
//!   end, and rustc stops it at the recursion limit.
//!
//! A query that was changed in another way is an error where `finish!` reads it: "was changed by a
//! check". It has not exactly one entry, or its `META` has an element that is not `attrs(..)`, or
//! its `{ STATE }` is not the one that `#[announce]` wrote.
//!
//! Listing a check twice, `#[announce(a::check, a::check)]`, is not an error. The list is
//! `[a!, a!, finish!]`.
//!
//! [announce-checks]: https://docs.rs/announce/latest/announce/attr.announce.html#checks-and-attributes-of-your-own
//! [calling]: https://docs.rs/announce/latest/announce/attr.announce.html#calling-a-trampoline

// `finish` is `pub(crate)`, not private: the hidden root re-exports `finish` and `try_finish`.
mod attrs;
pub(crate) mod finish;
mod run;

pub use attrs::CheckCall;
pub use run::{checker, owns, CheckInput};
