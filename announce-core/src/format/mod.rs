//! The wire format: the tokens of every call that announce makes, and the prefix
//! `@announce_format "2"` that starts them.
//!
//! The module also has the types and functions that read and write these tokens, for proc
//! macros that receive definitions or start chains:
//!
//! - Receive definitions: [`callback()`] runs a callback that parses its [`Input`].
//!   [`Input::gather`] asks for more definitions ([`Gather`]). [`Input::forward`] continues the
//!   chain. The docs of [`Input`] show a [real example](Input#a-real-example) of what a chain
//!   sends.
//! - Start a chain: [`ContList::invoke`] calls a trampoline from a proc macro. [`Cont`] is an
//!   element of the list.
//! - Redirect: [`redirect()`] forwards a derive or attribute to a renamed trampoline.
//! - Read META: [`Entry::find_meta`] finds an element. [`Meta::parse_args_with`] parses its args.
//!   [`Entry::owned_attrs`] and [`Entry::item_without_owned_attrs`] read owned
//!   attributes: [`OwnedAttrs`] is the set of names that checks own, and finds and removes the
//!   attributes in an item.
//! - Resolve relative types:
//!   [`Entry::type_leak`] reads the [`TypeLeak`] table of a definition announced with
//!   `repeater = ..`, which carries the errors of type-leak too (without a `repeater` the
//!   definition has none: `#[announce]` reports them there). [`Entry::item_resolved`] gives the
//!   item as a callback emits it: without the owned attributes, its types resolve in any crate,
//!   and it reports the errors that the copy writes. To accept some first, use type-leak's API on
//!   the table's [`referrer`](TypeLeak::referrer).
//! - Require the module of the definition: [`TypeLeak::resolve`] visits an item and returns the
//!   errors of its `type_leak(..)`, whose parts stay as written. [`Entry::same_context_check`]
//!   makes the check that compiles only where the call is in the module of the definition.
//! - Detect announce: every call that announce makes starts with the prefix
//!   `@announce_format "2"` ([`format_prefix()`], [`ANNOUNCE_FORMAT`], [`Input::format`]).
//! - Transform and check: running a transformer and running a check are in their own modules,
//!   [`announce::transform`](crate::transform) and [`announce::check`](crate::check).
//!   [`check_type`](crate::check::check_type) and [`check_trait`](crate::check::check_trait)
//!   there write the `announce::Announce` bound for a consumer.
//!
//! As `announce::format`, this module needs the feature `proc-macro-api` of
//! `announce`, which is on by default (`default-features = false` leaves it out, for
//! `no_std` definitions).
//!
//! # The wire format
//!
//! A callback receives these tokens:
//!
//! ```text
//! @announce_format "2" (OPTIONS)? [LIST] ENTRY* REST
//! ```
//!
//! - `@announce_format "2"`: the *format prefix*. Every call that announce makes to
//!   the next element of a chain starts with it, whatever the element is: a
//!   trampoline, a transformer, a callback, a check. `"2"` is the version of the wire
//!   format ([`ANNOUNCE_FORMAT`]); it changes when this format changes in a way an old
//!   reader cannot read. A call written by hand does not need the prefix, and every
//!   parser of announce reads a call with or without it ([`Input::format`] is the
//!   version found). A call with another version is one compile error that names both
//!   versions, because the item and the macro that reads it were built with
//!   incompatible versions of announce. [How a macro of your own detects the
//!   prefix](#detecting-a-call-from-announce).
//!   It starts every call that announce makes, also the call of the sentinel of the runner,
//!   `NAME! { @announce_format "2" @__announce_exists }`.
//!   (The *runner* is the hidden attribute that `#[announce]` puts on an item that has other
//!   attributes. Its arguments have their own marker, `__announce_format_version = "2"`: it
//!   versions the encoding of the arguments of an attribute, which the runners of two
//!   versions of announce compare when they meet on one item. The runner is not a call of a
//!   chain, and has no `@announce_format`; the calls of a chain are not attributes, and have
//!   no `__announce_format_version`.)
//! - `OPTIONS`: global options, forwarded unchanged by every hop. Only a leading
//!   `expr` has a meaning: it puts the chain in expression position, where derive
//!   and attribute elements are refused ([`is_expression_position`]). The rest is
//!   free for helpers ([`Input::has_option`]).
//! - `LIST`: the *continuation list*, the calls still to make, head first. The head
//!   is the macro that is called. An element ([`Cont`]) is `path!`,
//!   `#[derive(path)] Name` or `#[attr] Name`. The last two are the derive and
//!   attribute route: `Name` is a dummy enum that carries the tokens, and a derive or
//!   attribute macro hands them on with [`redirect`].
//! - `ENTRY`: `KEY => [META] { ITEM }`, one per definition ([`Entry`]). `KEY` is the
//!   list element that produced the entry, as written.
//! - `REST`: tokens that the protocol never touches. A parser reads entries greedily,
//!   so wrap a `REST` that starts like an entry.
//!
//! How a chain runs:
//!
//! - Each macro drops its own element (the head) from the list, adds an entry, and
//!   calls the next element with the rest of the list. The last element is the
//!   callback: it runs once, with one entry per trampoline.
//! - New entries go in front, so they are newest first.
//!   [`Input::entries_in_order`] gives oldest first.
//! - `[META]` is always written, even when empty (`[]`).
//! - A trampoline can get the prefixes `@__announce_self { PATH }` and
//!   `@__announce_dollar { $ }` after the format prefix, before the rest of this input:
//!   `@announce_format "2" @__announce_self { PATH } @__announce_dollar { $ } ..`. Only
//!   trampolines and [`redirect`] use them. Parsing an [`Input`] skips them.
//! - The calls that announce makes to a check have the prefix too: the query
//!   `@announce_format "2" @__announce_attrs [..] { STATE }` and the check itself,
//!   `@announce_format "2" (ARGS), ITEM` ([`check`](crate::check)).
//!
//! `META` holds these elements, as the definer wrote them:
//!
//! - `path` or `path(args)`: a check (`#[announce(path(args))]`);
//! - `path(args)`: a `meta = path(args)` entry, never called ([`Entry::find_meta`]);
//! - `mock(path)`: the item stands in for the item at `path` ([`Entry::mock`]);
//! - `attrs(a, b)`: the attribute names that checks own ([`OwnedAttrs`], read by
//!   [`Entry::owned_attrs`]);
//! - `type_leak(repeater = .., id = .., context = .., referrer = [..])`: the type table of a
//!   `repeater`, with the errors of type-leak that no repeater can carry ([`Entry::type_leak`]).
//!   It is there for every definition with a `repeater`, and for no other: without a `repeater`
//!   nothing is carried, and an error of type-leak is an error at the definition.
//!
//! The bare names `mock`, `type_leak` and `attrs` (one segment, no leading `::`) belong to
//! announce. A check or `meta` entry of the definer cannot have them: `#[announce]` refuses
//! them at the definition, and a path such as `my_lib::mock` is fine. So a reader that finds
//! one of these names knows that announce wrote it.
//!
//! Ignore elements you do not know.
//!
//! ```
//! # use announce_core as announce;
//! use announce::format::Input;
//!
//! let input: Input = syn::parse_quote! {
//!     @announce_format "2"
//!     [cb!]
//!     a::F! => [my_lib::check, mock(::core::iter::Iterator)] { pub trait F {} }
//!     REST tokens
//! };
//! assert_eq!(input.format.as_deref(), Some("2"));
//! let entry = &input.entries[0];
//! assert!(entry.find_meta("check").is_some());
//! assert!(entry.mock().is_some());
//! assert_eq!(input.rest.to_string(), "REST tokens");
//!
//! // A call by hand has no prefix, and parses as well.
//! let by_hand: Input = syn::parse_quote! { [cb!] a::F! => [] { pub trait F {} } };
//! assert_eq!(by_hand.format, None);
//!
//! // Another version is one error, which names the version found and the one read.
//! let err = syn::parse2::<Input>(syn::parse_quote! { @announce_format "1" [cb!] }).unwrap_err();
//! assert!(err.to_string().contains("found `@announce_format \"1\"`"));
//! assert!(err.to_string().contains("expected `@announce_format \"2\"`"));
//! ```
//!
//! # Detecting a call from announce
//!
//! A macro of your own, a `macro_rules!` callback, check or transformer, can match
//! the prefix to know that announce called it, and which version of the wire format
//! the call has. Put the arm for the prefix first. The arm for the call by hand
//! (without it) stays, if you want one:
//!
//! ```
//! macro_rules! who_calls {
//!     // Called by announce: the prefix, then `[LIST] ENTRY* REST`.
//!     (@announce_format "2" [$($list:tt)*] $($rest:tt)*) => {
//!         const CALLER: &str = "announce";
//!     };
//!     // Called by hand, or with a version that this macro does not know.
//!     ($($rest:tt)*) => {
//!         const CALLER: &str = "not announce, or another format";
//!     };
//! }
//!
//! who_calls! { @announce_format "2" [who_calls!] }
//! assert_eq!(CALLER, "announce");
//! ```
//!
//! A macro that forwards the call to the next element starts the forwarded call with
//! the prefix again; [`Input::forward`] does it, and [`format_prefix`] gives the
//! tokens to a proc macro that builds the call itself. A `macro_rules!` callback
//! that is written for one version only says so in its pattern, as above: a call
//! with another version matches no arm, and rustc reports the call.
//!

mod callback;
mod cont;
mod derive_route;
mod entry;
mod input;
mod owned;
mod typeleak;

pub use callback::callback;
pub use cont::{is_expression_position, Cont, ContList};
pub use derive_route::redirect;
pub use entry::{Entry, Meta};
pub use input::{Gather, Input};
pub use owned::OwnedAttrs;
pub(crate) use owned::META_NAME;
pub use typeleak::TypeLeak;

use proc_macro2::{Ident, Span, TokenStream};
use syn::parse::ParseStream;
use syn::{Result, Token};
use template_quote::quote;

/// The version of the wire format, as written in the prefix `@announce_format "2"`
/// that starts every call announce makes ([`format_prefix`]).
///
/// Bump it when the wire format changes in a way that a parser of the old version
/// cannot read ([the wire format](crate::format)). A parser of this crate
/// accepts a call without the prefix (written by hand), and a call with this version.
/// Any other version is an error that names both versions.
pub const ANNOUNCE_FORMAT: &str = "2";

/// The word after the `@` of the prefix: `@announce_format "2"`.
const FORMAT_TAG: &str = "announce_format";

/// The start of every error about a version that is not [`ANNOUNCE_FORMAT`].
const FORMAT_ERROR: &str = "announce: incompatible wire format";

/// The prefix `@announce_format "2"`, with the version [`ANNOUNCE_FORMAT`].
///
/// Every call that announce makes to the next element of a chain starts with these
/// tokens, before everything else (`@__announce_self { .. }`, `(OPTIONS)`, `[LIST]`).
/// A macro of your own can match them to know that it was called by announce
/// ([the wire format](crate::format)). A proc macro that builds such a call
/// by hand starts it with this.
pub fn format_prefix() -> TokenStream {
    quote! { @announce_format #ANNOUNCE_FORMAT }
}

/// The error for a call with `@announce_format "found"`.
fn format_error(span: Span, found: &str) -> syn::Error {
    syn::Error::new(
        span,
        format!(
            "{}: found `@announce_format {:?}`, expected `@announce_format {:?}`. The item was \
             announced, or the macro that reads it was built, with another version of \
             `announce`, whose wire format this version cannot read: use one version of \
             `announce` in the whole chain",
            FORMAT_ERROR, found, ANNOUNCE_FORMAT
        ),
    )
}

/// Whether `e` is the error of [`format_error`].
pub(crate) fn is_format_error(e: &syn::Error) -> bool {
    e.to_string().starts_with(FORMAT_ERROR)
}

/// Reads the prefix `@announce_format "VERSION"` if the input starts with it, and
/// returns the version. A version other than [`ANNOUNCE_FORMAT`] is an error. Nothing
/// is consumed when the input starts with anything else (a call written by hand).
pub(crate) fn parse_format(input: ParseStream) -> Result<Option<String>> {
    if !input.peek(Token![@]) {
        return Ok(None);
    }
    let fork = input.fork();
    let _: Token![@] = fork.parse()?;
    match fork.parse::<Ident>() {
        Ok(i) if i == FORMAT_TAG => {}
        _ => return Ok(None),
    }
    let lit: syn::LitStr = fork.parse().map_err(|e| {
        syn::Error::new(
            e.span(),
            "announce: `@announce_format` must be followed by a string literal, like \
             `@announce_format \"2\"`",
        )
    })?;
    syn::parse::discouraged::Speculative::advance_to(input, &fork);
    let found = lit.value();
    if found != ANNOUNCE_FORMAT {
        return Err(format_error(lit.span(), &found));
    }
    Ok(Some(found))
}

/// Splits the prefix `@announce_format "VERSION"` off the start of `ts`, whatever the
/// version is. The prefix is `None` when `ts` does not start with it.
pub(crate) fn split_format(ts: TokenStream) -> (Option<TokenStream>, TokenStream) {
    use proc_macro2::TokenTree;
    let mut it = ts.into_iter();
    let first: Vec<TokenTree> = it.by_ref().take(3).collect();
    let is_prefix = matches!(
        first.as_slice(),
        [TokenTree::Punct(p), TokenTree::Ident(i), TokenTree::Literal(_)]
            if p.as_char() == '@' && i == FORMAT_TAG
    );
    if is_prefix {
        (Some(first.into_iter().collect()), it.collect())
    } else {
        (None, first.into_iter().chain(it).collect())
    }
}

/// The format prefix `@announce_format "2"` of every call.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{check, CheckCall, CheckInput, Query};
    use crate::format::derive_route::payload;
    use crate::transform::transformer;
    use proc_macro2::{Punct, Spacing};
    use syn::Path;
    use template_quote::ToTokens;

    fn s(ts: impl ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    /// What every call of announce starts with, without whitespace.
    const PREFIX: &str = "@announce_format\"2\"";

    #[test]
    fn the_version_is_written_once_and_the_prefix_is_made_of_it() {
        assert_eq!(ANNOUNCE_FORMAT, "2");
        assert_eq!(s(format_prefix()), PREFIX);
        assert_eq!(
            s(format_prefix()),
            format!("@announce_format{:?}", ANNOUNCE_FORMAT)
        );
    }

    #[test]
    fn input_reads_a_call_with_the_prefix_and_one_without() {
        let with: Input = syn::parse_quote! { @announce_format "2" (expr) [cb!] REST };
        assert_eq!(with.format.as_deref(), Some(ANNOUNCE_FORMAT));
        assert!(with.has_option("expr"));
        assert_eq!(s(&with.rest), "REST");
        let without: Input = syn::parse_quote! { (expr) [cb!] REST };
        assert_eq!(without.format, None);
        assert_eq!(s(&without.rest), "REST");
        // The rest of the input is read the same way.
        assert_eq!(s(&with.list), s(&without.list));
        // The prefix is first; the prefixes of the trampolines follow it.
        let all: Input = syn::parse_quote! {
            @announce_format "2" @__announce_self { a::b } @__announce_dollar { $ } (x) [cb!] REST
        };
        assert_eq!(all.format.as_deref(), Some("2"));
        assert!(all.has_option("x"));
        assert_eq!(s(&all.rest), "REST");
        // Entries and a REST that looks like an entry do not hide the prefix.
        let e: Input = syn::parse_quote! {
            @announce_format "2" [cb!] a::F! => [] { struct F; } b::G! => [] { struct G; }
        };
        assert_eq!(e.entries.len(), 2);
    }

    #[test]
    fn the_prefix_after_the_other_prefixes_is_not_a_prefix() {
        let late = syn::parse2::<Input>(template_quote::quote! {
            @__announce_self { a::b } @announce_format "2" [cb!]
        });
        assert!(late.is_err());
        // Two of them are not one either.
        let twice = syn::parse2::<Input>(template_quote::quote! {
            @announce_format "2" @announce_format "2" [cb!]
        });
        assert!(twice.is_err());
    }

    #[test]
    fn another_version_is_one_error_that_names_both() {
        let e = syn::parse2::<Input>(template_quote::quote! { @announce_format "1" [cb!] })
            .unwrap_err()
            .to_string();
        assert_eq!(
            e.matches("announce: incompatible wire format").count(),
            1,
            "{}",
            e
        );
        assert!(
            e.contains("found `@announce_format \"1\"`")
                && e.contains("expected `@announce_format \"2\"`"),
            "{}",
            e
        );
        // The same error from every parser.
        let query = template_quote::quote! { @announce_format "7" @__announce_attrs [ f! ] { } };
        let call = template_quote::quote! { @announce_format "7" (), struct S; };
        let errors = vec![
            syn::parse2::<CheckCall>(query.clone()).err().unwrap(),
            syn::parse2::<CheckCall>(call.clone()).err().unwrap(),
            syn::parse2::<Query>(query).err().unwrap(),
            syn::parse2::<CheckInput>(call).err().unwrap(),
        ];
        for e in errors {
            let e = e.to_string();
            assert!(
                e.starts_with("announce: incompatible wire format")
                    && e.contains("found `@announce_format \"7\"`")
                    && e.contains("expected `@announce_format \"2\"`"),
                "{}",
                e
            );
        }
    }

    #[test]
    fn a_prefix_without_a_string_is_an_error() {
        for bad in [
            template_quote::quote! { @announce_format [cb!] },
            template_quote::quote! { @announce_format 1 [cb!] },
            template_quote::quote! { @announce_format },
        ] {
            let e = syn::parse2::<Input>(bad).unwrap_err().to_string();
            assert!(e.contains("followed by a string literal"), "{}", e);
        }
        // `@` and another word is not the prefix: the input is read as it is.
        let e = syn::parse2::<Input>(template_quote::quote! { @other [cb!] })
            .unwrap_err()
            .to_string();
        assert!(!e.contains("wire format"), "{}", e);
    }

    #[test]
    fn checks_take_a_call_with_the_prefix_and_one_without() {
        for tokens in [
            template_quote::quote! { @announce_format "2" (a, b), struct S; },
            template_quote::quote! { (a, b), struct S; },
        ] {
            let i: CheckInput = syn::parse2(tokens.clone()).unwrap();
            assert_eq!(s(&i.args), "a,b");
            match syn::parse2::<CheckCall>(tokens).unwrap() {
                CheckCall::Run(i) => assert_eq!(s(&i.args), "a,b"),
                CheckCall::Query(_) => panic!("the check itself"),
            }
        }
        for tokens in [
            template_quote::quote! { @announce_format "2" @__announce_attrs [ me!, f! ] { st } },
            template_quote::quote! { @__announce_attrs [ me!, f! ] { st } },
        ] {
            let q: Query = syn::parse2(tokens.clone()).unwrap();
            assert_eq!(q.list.0.len(), 2);
            assert!(matches!(
                syn::parse2::<CheckCall>(tokens).unwrap(),
                CheckCall::Query(_)
            ));
            // The answer has the prefix, whatever the query had.
            assert!(
                s(q.answer(&OwnedAttrs::new())).starts_with(&format!("f!{{{}", PREFIX)),
                "{}",
                s(q.answer(&OwnedAttrs::new()))
            );
        }
        // `check` runs the closure for both forms of the check's own input.
        for tokens in [
            template_quote::quote! { @announce_format "2" (), struct S; },
            template_quote::quote! { (), struct S; },
        ] {
            let mut ran = false;
            let out = check(tokens, &[], |_| {
                ran = true;
                Ok(TokenStream::new())
            });
            assert!(ran && out.is_empty());
        }
        // The query of the other version is a `compile_error!`, and the check is not run.
        let out = s(check(
            template_quote::quote! { @announce_format "3" @__announce_attrs [ me!, f! ] { st } },
            &[],
            |_| unreachable!(),
        ));
        assert!(
            out.starts_with("::core::compile_error!") && out.contains("incompatiblewireformat"),
            "{}",
            out
        );
    }

    #[test]
    fn every_call_that_a_helper_makes_starts_with_the_prefix() {
        let starts = |ts: TokenStream| {
            let out = s(&ts);
            // `path!{` + prefix, or the prefix in the payload of a dummy.
            assert!(
                out.contains(&format!("!{{{}", PREFIX))
                    || out.contains(&format!("stringify!{{{}", PREFIX)),
                "{}",
                out
            );
            // And it is first: nothing but the macro path comes before it.
            let at = out.find(PREFIX).unwrap();
            assert!(
                out[..at].ends_with("!{") || out[..at].ends_with("stringify!{"),
                "{}",
                out
            );
            assert_eq!(out.matches(PREFIX).count(), 1, "{}", out);
        };
        let input: Input = syn::parse_quote! { [me!, next!] a::F! => [] { struct F; } (rest) };
        // `forward`, `fetch` and `gather`.
        starts(input.forward().unwrap());
        starts(input.fetch([Cont::bang(syn::parse_quote!(g::G))]));
        match input.gather([Cont::bang(syn::parse_quote!(g::G))]) {
            Gather::Fetch(ts) => starts(ts),
            Gather::Ready(_) => panic!("g::G is not there"),
        }
        // `forward_transformed`.
        starts(input.forward_transformed(input.entries[0].clone()).unwrap());
        // `ContList::invoke` and `invoke_with_options`, for a macro head and for a
        // derive or attribute head (the prefix is first in the payload of the dummy).
        let bang: ContList = [Cont::bang(syn::parse_quote!(p::cb))].into_iter().collect();
        starts(bang.invoke(TokenStream::new()));
        starts(bang.invoke_with_options(Some(&template_quote::quote!(expr)), TokenStream::new()));
        let derive: ContList = [
            Cont::derive(syn::parse_quote!(p::D)),
            Cont::bang(syn::parse_quote!(cb)),
        ]
        .into_iter()
        .collect();
        let dummy = derive.invoke(template_quote::quote!(body));
        starts(dummy.clone());
        assert!(s(payload(dummy.clone()).unwrap()).starts_with(&format!("{}[", PREFIX)));
        // `redirect`: the prefix is first, before the two prefixes of the trampoline.
        let out = redirect(dummy, &syn::parse_quote!(::x::Y)).unwrap();
        starts(out.clone());
        assert!(s(out).starts_with(&format!(
            "::x::Y!{{{}@__announce_self{{::x::Y}}@__announce_dollar{{$}}",
            PREFIX
        )));
        // The query of a check, and the answer of `check`.
        let q: Query = syn::parse_quote! { @__announce_attrs [ me!, f! ] { st } };
        starts(q.answer(&OwnedAttrs::new()));
        starts(check(
            template_quote::quote! { @__announce_attrs [ me!, f! ] { st } },
            &[syn::parse_quote!(a)],
            |_| unreachable!(),
        ));
    }

    #[test]
    fn the_callback_and_transformer_functions_take_and_write_the_prefix() {
        let call = |prefix: TokenStream| {
            template_quote::quote! { #prefix [me!, next!] a::S! => [] { struct S; } NAME }
        };
        let with = call(format_prefix());
        let without = call(TokenStream::new());
        // `callback` reads a call with the prefix and one without.
        for input in [with.clone(), without.clone()] {
            let out = callback(input, |i| {
                let name: syn::Ident = i.rest_as()?;
                Ok(template_quote::quote! { const #name: usize = 1; })
            });
            assert_eq!(s(out), "constNAME:usize=1;");
        }
        // What it forwards has the prefix, whatever it got.
        for input in [with.clone(), without.clone()] {
            let out = s(callback(input, |i| Ok(i.forward().unwrap())));
            assert!(out.starts_with(&format!("next!{{{}", PREFIX)), "{}", out);
        }
        // `transformer` forwards the rewritten entry with the prefix, too.
        for input in [with.clone(), without] {
            let out = s(transformer(input, |mut entry| {
                entry.meta.push(syn::parse_quote!(seen));
                Ok(entry)
            }));
            assert!(
                out.starts_with(&format!("next!{{{}[next!]a::S!=>[seen]", PREFIX)),
                "{}",
                out
            );
        }
        // Another version is one error from both, naming both versions.
        let other = template_quote::quote! { @announce_format "5" [me!, next!] a::S! => [] { struct S; } NAME };
        for out in [
            s(callback(other.clone(), |_| unreachable!())),
            s(transformer(other, |_| unreachable!())),
        ] {
            assert!(
                out.starts_with("::core::compile_error!")
                    && out.contains(
                        "found`@announce_format\\\"5\\\"`,expected`@announce_format\\\"2\\\"`"
                    ),
                "{}",
                out
            );
        }
    }

    #[test]
    fn a_call_without_the_prefix_is_never_checked_for_a_version() {
        // Nothing given, nothing validated: every parser of announce reads the call as it
        // is, with no version and no error about one. (A given version that is not ours is
        // the error: `another_version_is_one_error_that_names_both`.)
        let no_error = |what: &str, out: &str| {
            assert!(
                !out.contains("wire format") && !out.contains("compile_error"),
                "{}: {}",
                what,
                out
            );
        };
        let dollar = Punct::new('$', Spacing::Alone);
        // `Input`: with the options, the prefixes of a trampoline, and an entry.
        let calls = [
            template_quote::quote! { [cb!] },
            template_quote::quote! { (expr) [cb!] a::F! => [] { struct F; } REST },
            template_quote::quote! { @__announce_dollar { #dollar } [cb!] REST },
            template_quote::quote! {
                @__announce_self { ::a::F } @__announce_dollar { #dollar } (o) [cb!] REST
            },
        ];
        for call in calls {
            let input: Input = syn::parse2(call.clone()).unwrap();
            assert_eq!(input.format, None, "{}", s(&call));
            // What it fetches has the prefix of this version.
            let fetched = s(input.fetch([Cont::bang(syn::parse_quote!(g::G))]));
            assert!(fetched.contains(&format!("!{{{}", PREFIX)), "{}", fetched);
            // And the callback function reads it.
            let out = s(callback(call.clone(), |_| Ok(TokenStream::new())));
            assert_eq!(out, "", "{}", s(&call));
        }
        // `Query` and `CheckCall`, `CheckInput`, `check`.
        let query = template_quote::quote! { @__announce_attrs [ me!, f! ] { st } };
        let own = template_quote::quote! { (a), struct S; };
        let q: Query = syn::parse2(query.clone()).unwrap();
        no_error(
            "Query::answer",
            &s(q.answer(&OwnedAttrs::from_strs(&["x"]))),
        );
        assert!(matches!(
            syn::parse2::<CheckCall>(query.clone()).unwrap(),
            CheckCall::Query(_)
        ));
        assert!(matches!(
            syn::parse2::<CheckCall>(own.clone()).unwrap(),
            CheckCall::Run(_)
        ));
        syn::parse2::<CheckInput>(own.clone()).unwrap();
        let answered = s(check(query, &[syn::parse_quote!(x)], |_| unreachable!()));
        no_error("check (query)", &answered);
        assert!(
            answered.starts_with(&format!("f!{{{}", PREFIX)),
            "{}",
            answered
        );
        let mut ran = false;
        let out = check(own, &[syn::parse_quote!(x)], |_| {
            ran = true;
            Ok(TokenStream::new())
        });
        assert!(ran && out.is_empty());
        // `callback` and `transformer` on a call by hand: no error, whatever they emit.
        let call = template_quote::quote! { [me!, next!] a::S! => [] { struct S; } NAME };
        no_error(
            "callback",
            &s(callback(call.clone(), |i| Ok(i.forward().unwrap()))),
        );
        no_error("transformer", &s(transformer(call, Ok)));
        // `redirect` on a dummy whose payload has no prefix: it writes ours.
        let dummy = template_quote::quote! {
            #[derive(p::D)]
            enum N { __AnnouncePayload = (stringify!{ [cb!] rest }, 0).1 }
        };
        let out = redirect(dummy, &syn::parse_quote!(::x::Y)).unwrap();
        no_error("redirect", &s(&out));
        assert!(s(out).starts_with(&format!("::x::Y!{{{}", PREFIX)));
    }

    #[test]
    fn check_answers_a_query_with_the_prefix_and_without_it() {
        let answer = |tokens: TokenStream| {
            s(check(
                tokens,
                &[syn::parse_quote!(my_lib)],
                |_| unreachable!(),
            ))
        };
        let with = answer(template_quote::quote! {
            @announce_format "2" @__announce_attrs [ me!, f! ] { st }
        });
        let without = answer(template_quote::quote! { @__announce_attrs [ me!, f! ] { st } });
        assert_eq!(with, without);
        assert_eq!(
            with,
            format!("f!{{{}@__announce_attrs[f!]{{stattrs(my_lib)}}}}", PREFIX)
        );
    }

    #[test]
    fn redirect_moves_the_prefix_of_the_payload_to_the_front_and_keeps_its_version() {
        let dollar = Punct::new('$', Spacing::Alone);
        let dummy = |payload: TokenStream| {
            template_quote::quote! {
                #[derive(p::D)]
                enum N { __AnnouncePayload = (stringify!{ #payload }, 0).1 }
            }
        };
        let target: Path = syn::parse_quote!(::x::Y);
        // A payload with the prefix: moved, not copied.
        let out = redirect(
            dummy(template_quote::quote!(@announce_format "2" [cb!] rest)),
            &target,
        )
        .unwrap();
        assert_eq!(
            s(out),
            format!(
                "::x::Y!{{{}@__announce_self{{::x::Y}}@__announce_dollar{{{}}}[cb!]rest}}",
                PREFIX,
                dollar.as_char()
            )
        );
        // The version of the maker is kept, so that the trampoline reports the mismatch.
        let out = redirect(
            dummy(template_quote::quote!(@announce_format "9" [cb!] rest)),
            &target,
        )
        .unwrap();
        assert!(s(out).starts_with("::x::Y!{@announce_format\"9\"@__announce_self"));
        // A dummy that was made by hand, without the prefix, gets this version.
        let out = redirect(dummy(template_quote::quote!([cb!] rest)), &target).unwrap();
        assert!(s(out).starts_with(&format!("::x::Y!{{{}@__announce_self", PREFIX)));
        // A payload that is shorter than the prefix is left alone.
        let out = redirect(dummy(template_quote::quote!(@announce_format)), &target).unwrap();
        assert!(s(out).ends_with("@__announce_dollar{$}@announce_format}"));
    }
}
