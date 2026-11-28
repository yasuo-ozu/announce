//! The tokens that announce passes from one macro to the next, and the types and functions that
//! read and write them.
//!
//! You use this module to write a callback macro, or a proc macro that receives definitions or
//! starts a call. As `announce::format`, it needs the feature `proc-macro-api` of `announce`. This
//! feature is on by default. `default-features = false` leaves it out, for `no_std` definitions.
//!
//! # Terms
//!
//! - **Trampoline**: the `macro_rules!` macro that `#[announce]` emits next to an item. It has the
//!   name of the item. A call to it sends the definition on to the next macro.
//! - **Chain**: the series of calls that one call to a trampoline starts. Each macro in the chain
//!   makes the call to the next one.
//! - **Callback**: the last macro of a chain. It runs once, and receives every definition that the
//!   chain collected.
//! - **Transformer**: a macro in the middle of a chain that rewrites a definition.
//! - **Check**: a macro that runs where an item is defined, and can reject the item.
//!
//! # The wire format
//!
//! The *wire format* is the shape of the tokens in a chain. A callback receives these tokens, and
//! [`Input`] parses them:
//!
//! ```text
//! @announce_format "2" (OPTIONS)? [LIST] ENTRY* REST
//! ```
//!
//! Here `?` means "at most once" and `*` means "any number of times". The parentheses and the
//! brackets are tokens of the call. These are the parts:
//!
//! - `@announce_format "2"`: the *format prefix*. It marks a call that announce made, and gives
//!   the version of the format. See [The format prefix](#the-format-prefix).
//! - `OPTIONS`: global options. Every macro of the chain forwards them unchanged. Only a leading
//!   `expr` has a meaning: it puts the chain in expression position, where derive and attribute
//!   elements are refused ([`is_expression_position`]). The rest is free for helpers
//!   ([`Input::has_option`]).
//! - `LIST`: the *continuation list*. It holds the calls still to make, head first. The head is
//!   the macro that is called. An element ([`Cont`]) has one of these forms:
//!   - `path!`
//!   - `#[derive(path)] Name`
//!   - `#[attr] Name`
//!
//!   The last two are the derive and attribute route. `Name` is a dummy enum that carries the
//!   tokens. A derive or attribute macro hands them on with [`redirect`].
//! - `ENTRY`: `KEY => [META] { ITEM }`, one for each definition ([`Entry`]). `ITEM` is the
//!   definition. `KEY` is the list element that produced the entry, as written. `META` is what
//!   the definer attached to the definition (see [META](#meta)).
//! - `REST`: tokens that the protocol never touches. A parser reads entries greedily, so wrap a
//!   `REST` that starts like an entry in a group.
//!
//! ## How a chain runs
//!
//! - Each macro drops its own element (the head) from the list, and calls the next element with
//!   the rest of the list. A trampoline also adds its entry.
//! - The last element is the callback. It runs once, with one entry per trampoline.
//! - New entries go in front, so entries are newest first. [`Input::entries_in_order`] gives them
//!   oldest first.
//!
//! ## META
//!
//! `META` is always written, even when empty (`[]`). It can hold these elements:
//!
//! - `path` or `path(args)`: a check, as the definer wrote it (`#[announce(path(args))]`).
//! - `path(args)`: a `meta = path(args)` entry, as the definer wrote it. Announce never calls it
//!   ([`Entry::find_meta`]).
//! - `mock(path)`: the item stands in for the item at `path` ([`Entry::mock`]).
//! - `attrs(a, b)`: the attribute names that checks own (read by [`Entry::owned_attrs`]).
//! - `type_leak(repeater = .., id = .., context = .., referrer = [..])`: the type table of a
//!   *repeater* ([`Entry::type_leak`]). A repeater is a module of the defining crate that carries
//!   the types that do not resolve in other crates (the option `repeater = ..` of `#[announce]`).
//!   The table also holds the errors of [type-leak](https://docs.rs/type-leak) that no repeater
//!   can carry. It is there for every definition with a `repeater`, and for no other. Without a
//!   `repeater` nothing is carried, and an error of type-leak is an error at the definition.
//!
//! The bare names `mock`, `type_leak` and `attrs` (one segment, no leading `::`) belong to
//! announce. `#[announce]` refuses them in a check or a `meta` entry at the definition. A path
//! such as `my_lib::mock` is fine. So when a reader finds one of these names, announce wrote it.
//!
//! Ignore elements you do not know.
//!
//! ## Example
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
//! # Types and functions
//!
//! - **Receive definitions.** [`callback()`] runs a callback that parses its [`Input`].
//!   [`Input::gather`] asks for more definitions ([`Gather`]). [`Input::forward`] continues the
//!   chain. The docs of [`Input`] show a [real example](Input#a-real-example) of what a chain
//!   sends.
//! - **Start a chain.** [`ContList::invoke`] calls a trampoline from a proc macro. [`Cont`] is an
//!   element of the list.
//! - **Redirect.** [`redirect()`] forwards a derive or attribute to a renamed trampoline. The
//!   option `macro_name` of `#[announce]` renames a trampoline, when a derive or attribute macro
//!   owns the name of the item.
//! - **Read META.** [`Entry::find_meta`] finds an element. [`Meta::parse_args_with`] parses its
//!   args. A check can *own* attribute names: then the item can have attributes of your own, such
//!   as `#[my_lib(skip)]` ([what a name matches](crate::check#what-an-owned-name-matches)).
//!   [`Entry::owned_attrs`] gives the names, [`Entry::owned_attributes`] the attributes in the
//!   item, and [`Entry::item_without_owned_attrs`] the item without them.
//! - **Resolve relative types.** A *relative* type depends on where it is written, so it can mean
//!   something else in another crate.
//!   - [`Entry::type_leak`] reads the [`TypeLeak`] table of a definition announced with
//!     `repeater = ..`. The table also carries the errors of type-leak. A definition without a
//!     `repeater` has no table: `#[announce]` reports these errors at the definition.
//!   - [`Entry::item_resolved`] gives the item as a callback emits it. It has no owned
//!     attributes, and its types resolve in any crate. It also reports the errors that the copy
//!     writes. To accept some of the errors first, use the API of type-leak on the
//!     [`referrer`](TypeLeak::referrer) of the table.
//! - **Require the module of the definition.** [`TypeLeak::resolve`] visits an item and returns
//!   the errors of its `type_leak(..)` element. The parts of the item that these errors name stay
//!   as written. [`Entry::same_context_check`] makes a check that compiles only where the call is
//!   in the module of the definition.
//! - **Detect announce.** Every call that announce makes starts with the prefix
//!   `@announce_format "2"`. [`format_prefix()`] gives its tokens, [`ANNOUNCE_FORMAT`] is the
//!   version, and [`Input::format`] is the version that a call has.
//! - **Transform and check.** Running a transformer and running a check are in their own modules,
//!   [`announce::transform`](crate::transform) and [`announce::check`](crate::check).
//!
//! # The format prefix
//!
//! `@announce_format "2"` starts every call that announce makes to the next element of a chain.
//! It does so whatever the element is: a trampoline, a transformer, a callback or a check.
//!
//! - `"2"` is the version of the wire format ([`ANNOUNCE_FORMAT`]). It changes when the format
//!   changes in a way that an old reader cannot read.
//! - A call written by hand does not need the prefix. Every parser of announce reads a call with
//!   or without it. [`Input::format`] is the version found.
//! - A call with another version is one compile error that names both versions: the version
//!   found and the version read. It means that the item and the macro that reads it were built
//!   with incompatible versions of announce.
//! - To detect the prefix in a macro of your own, see
//!   [how a macro of your own detects the prefix](#detecting-a-call-from-announce).
//! - A trampoline can get two more prefixes after the format prefix, before the rest of the
//!   input: `@announce_format "2" @__announce_self { PATH } @__announce_dollar { $ } ..`. Only
//!   trampolines and [`redirect`] use them. Parsing an [`Input`] skips them.
//! - The calls that announce makes to a check have the prefix too: the query,
//!   `@announce_format "2" [..] NAME! => [..] { ITEM } REST`, and the check itself,
//!   `@announce_format "2" (ARGS), ITEM` ([`check`](crate::check)). The query is an ordinary
//!   [`Input`] with one entry. [`Input::is_attrs_query`] tells it from a callback call, and only
//!   a check answers it ([`Input::answer`]): a callback or a transformer that gets one reports
//!   an error.
//!
//! The *runner* is a hidden attribute that `#[announce]` puts on an item that has other
//! attributes. It is not a call of a chain, so it has no `@announce_format`. Its arguments have
//! their own marker, `__announce_format_version = "2"`. This marker versions the encoding of the
//! arguments of an attribute. The runners of two versions of announce compare it when they meet
//! on one item. The calls of a chain are not attributes, so they have no
//! `__announce_format_version`.
//!
//! `#[announce]` also emits a *sentinel* next to an item that has a runner. It fails at the
//! definition if the runner never runs. For some items the sentinel is a call to the trampoline,
//! `NAME! { @announce_format "2" @__announce_exists }`. It has the prefix too.
//!
//! # Detecting a call from announce
//!
//! A macro of your own can tell that announce called it, and which version of the wire format
//! the call has. This works for a `macro_rules!` callback, check or transformer. Match the
//! prefix in the macro:
//!
//! - Put the arm for the prefix first.
//! - Keep an arm for a call by hand (without the prefix), if you want one.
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
//! A macro that forwards the call to the next element starts the forwarded call with the
//! prefix again:
//!
//! - [`Input::forward`] does it.
//! - [`format_prefix`] gives the tokens to a proc macro that builds the call itself.
//!
//! A `macro_rules!` callback that is written for one version only says so in its pattern, as
//! above. A call with another version matches no arm, and rustc reports the call.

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
pub(crate) use owned::{OwnedAttrs, META_NAME};
pub use typeleak::TypeLeak;

use proc_macro2::{Ident, Span, TokenStream};
use syn::parse::ParseStream;
use syn::{Result, Token};
use template_quote::quote;

/// The version of the wire format, as written in the prefix `@announce_format "2"`
/// that starts every call announce makes ([`format_prefix`]).
///
/// Bumped when the wire format changes in a way that a parser of the old version cannot read
/// ([the wire format](crate::format)). Any other version in a call is an error.
pub const ANNOUNCE_FORMAT: &str = "2";

const FORMAT_TAG: &str = "announce_format";

const FORMAT_ERROR: &str = "announce: incompatible wire format";

/// The prefix `@announce_format "2"`, with the version [`ANNOUNCE_FORMAT`].
///
/// Every call that announce makes to the next element of a chain starts with these tokens,
/// before everything else (`@__announce_self { .. }`, `(OPTIONS)`, `[LIST]`). A proc macro that
/// builds such a call by hand starts it with this ([the wire format](crate::format)).
pub fn format_prefix() -> TokenStream {
    quote! { @announce_format #ANNOUNCE_FORMAT }
}

/// The text of the error for a call with `@announce_format FOUND`: what comes before FOUND (a
/// literal, with its quotes) and what comes after it. A trampoline writes FOUND with
/// `stringify!`, so its error reads like the one of the parsers.
pub(crate) fn format_error_parts() -> (String, String) {
    (
        format!("{}: found `@announce_format ", FORMAT_ERROR),
        format!(
            "`, expected `@announce_format {:?}`. The item was announced, or the macro that \
             reads it was built, with another version of `announce`, whose wire format this \
             version cannot read: use one version of `announce` in the whole chain",
            ANNOUNCE_FORMAT
        ),
    )
}

fn format_error(span: Span, found: &str) -> syn::Error {
    let (head, tail) = format_error_parts();
    syn::Error::new(span, format!("{}{:?}{}", head, found, tail))
}

pub(crate) fn is_format_error(e: &syn::Error) -> bool {
    e.to_string().starts_with(FORMAT_ERROR)
}

/// Reads the prefix `@announce_format "VERSION"` if the input starts with it, and returns the
/// version. Another version than [`ANNOUNCE_FORMAT`] is an error. Nothing is consumed when the
/// input starts with anything else (a call written by hand).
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

/// Splits the prefix off the start of `ts`, whatever its version.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{checker, CheckCall, CheckInput};
    use crate::format::derive_route::payload;
    use crate::test_util::idents;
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

    const PREFIX: &str = "@announce_format\"2\"";

    /// The attribute query for `S`, as it reaches the check `me!`, after `prefix`.
    fn query(prefix: TokenStream) -> TokenStream {
        template_quote::quote! {
            #prefix [ me!, ::f::__private::finish! ] S! => [] { struct S; } { st }
        }
    }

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
        let query = template_quote::quote! { @announce_format "7" [ f! ] { } };
        let call = template_quote::quote! { @announce_format "7" (), struct S; };
        let errors = vec![
            syn::parse2::<CheckCall>(query.clone()).err().unwrap(),
            syn::parse2::<CheckCall>(call.clone()).err().unwrap(),
            syn::parse2::<Input>(query).err().unwrap(),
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
        for tokens in [query(format_prefix()), query(TokenStream::new())] {
            let q: Input = syn::parse2(tokens.clone()).unwrap();
            assert_eq!(q.list.0.len(), 2);
            assert!(q.is_attrs_query());
            assert!(matches!(
                syn::parse2::<CheckCall>(tokens).unwrap(),
                CheckCall::Query(_)
            ));
            // The answer has the prefix, whatever the query had.
            assert!(
                s(q.answer(&[])).starts_with(&format!("::f::__private::finish!{{{}", PREFIX)),
                "{}",
                s(q.answer(&[]))
            );
        }
        for tokens in [
            template_quote::quote! { @announce_format "2" (), struct S; },
            template_quote::quote! { (), struct S; },
        ] {
            let mut ran = false;
            let out = checker(tokens, &[], |_| {
                ran = true;
                Ok(TokenStream::new())
            });
            assert!(ran && out.is_empty());
        }
        // The query of the other version is a `compile_error!`, and the check is not run.
        let out = s(checker(
            template_quote::quote! { @announce_format "3" [ me!, f! ] S! => [] { struct S; } { st } },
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
        starts(input.forward().unwrap());
        starts(input.fetch([Cont::bang(syn::parse_quote!(g::G))]));
        match input.gather([Cont::bang(syn::parse_quote!(g::G))]) {
            Gather::Fetch(ts) => starts(ts),
            Gather::Ready(_) => panic!("g::G is not there"),
        }
        starts(input.forward_transformed(input.entries[0].clone()).unwrap());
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
        let out = redirect(dummy, &syn::parse_quote!(::x::Y)).unwrap();
        starts(out.clone());
        assert!(s(out).starts_with(&format!(
            "::x::Y!{{{}@__announce_self{{::x::Y}}@__announce_dollar{{$}}",
            PREFIX
        )));
        let q: Input = syn::parse2(query(TokenStream::new())).unwrap();
        starts(q.answer(&[]));
        starts(checker(
            query(TokenStream::new()),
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
        for input in [with.clone(), without.clone()] {
            let out = callback(input, |i| {
                let name: syn::Ident = i.rest_as()?;
                Ok(template_quote::quote! { const #name: usize = 1; })
            });
            assert_eq!(s(out), "constNAME:usize=1;");
        }
        for input in [with.clone(), without.clone()] {
            let out = s(callback(input, |i| Ok(i.forward().unwrap())));
            assert!(out.starts_with(&format!("next!{{{}", PREFIX)), "{}", out);
        }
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
        // A call without the prefix is read as it is: no version and no error about one.
        let no_error = |what: &str, out: &str| {
            assert!(
                !out.contains("wire format") && !out.contains("compile_error"),
                "{}: {}",
                what,
                out
            );
        };
        let dollar = Punct::new('$', Spacing::Alone);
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
            let fetched = s(input.fetch([Cont::bang(syn::parse_quote!(g::G))]));
            assert!(fetched.contains(&format!("!{{{}", PREFIX)), "{}", fetched);
            let out = s(callback(call.clone(), |_| Ok(TokenStream::new())));
            assert_eq!(out, "", "{}", s(&call));
        }
        let query = query(TokenStream::new());
        let own = template_quote::quote! { (a), struct S; };
        let q: Input = syn::parse2(query.clone()).unwrap();
        no_error("Input::answer", &s(q.answer(&idents(&["x"]))));
        assert!(matches!(
            syn::parse2::<CheckCall>(query.clone()).unwrap(),
            CheckCall::Query(_)
        ));
        assert!(matches!(
            syn::parse2::<CheckCall>(own.clone()).unwrap(),
            CheckCall::Run(_)
        ));
        syn::parse2::<CheckInput>(own.clone()).unwrap();
        let answered = s(checker(query, &[syn::parse_quote!(x)], |_| unreachable!()));
        no_error("check (query)", &answered);
        assert!(
            answered.starts_with(&format!("::f::__private::finish!{{{}", PREFIX)),
            "{}",
            answered
        );
        let mut ran = false;
        let out = checker(own, &[syn::parse_quote!(x)], |_| {
            ran = true;
            Ok(TokenStream::new())
        });
        assert!(ran && out.is_empty());
        let call = template_quote::quote! { [me!, next!] a::S! => [] { struct S; } NAME };
        no_error(
            "callback",
            &s(callback(call.clone(), |i| Ok(i.forward().unwrap()))),
        );
        no_error("transformer", &s(transformer(call, Ok)));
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
            s(checker(
                tokens,
                &[syn::parse_quote!(my_lib)],
                |_| unreachable!(),
            ))
        };
        let with = answer(query(format_prefix()));
        let without = answer(query(TokenStream::new()));
        assert_eq!(with, without);
        assert_eq!(
            with,
            format!(
                "::f::__private::finish!{{{}[::f::__private::finish!]S!=>[attrs(my_lib),]{{structS;}}{{st}}}}",
                PREFIX
            )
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
