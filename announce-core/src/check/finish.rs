//! The attribute query round trip of `#[announce(check, ..)]`: the query that
//! `#[announce]` sends through the checks, and `finish`, the macro that ends it.
//!
//! The protocol that the checks see is documented in [`crate::check`].
//! This is the part around it: the state that travels in `{ STATE }` and what
//! `finish` does with it.
//!
//! The list in the query is headed by the macro that is called, so `finish!`
//! always receives `[ finish! ]`:
//!
//! ```text
//! a::check! { @announce_format "1" @__announce_attrs [ a::check!, b::check!, ANNOUNCE::__private::finish! ] { STATE } }
//! b::check! { @announce_format "1" @__announce_attrs [ b::check!, ANNOUNCE::__private::finish! ] { STATE attrs(..) } }
//! ANNOUNCE::__private::finish! { @announce_format "1" @__announce_attrs [ ANNOUNCE::__private::finish! ] { STATE attrs(..) } }
//! ```
//!
//! Every call starts with the format prefix `@announce_format "1"`, as all calls of
//! announce do (see [`crate::format::Input`]). The checks are user macros, so the
//! query is written with the prefix, and a check that forwards it writes the prefix
//! again. `finish!` is ours: it reads the query with or without the prefix, since a
//! check written by hand may forward it without, and reports another version as one
//! error that names both versions.
//!
//! ```text
//! STATE := '[' RANDOM 'u64' ';' 'attr' '(' OPTIONS ')' '{' ITEM '}' ']'  ('attrs' '(' IDENT,* ')')*
//! ```
//!
//! The first group is written by `#[announce]` and is only read by `finish`. The
//! `attrs(..)` groups are what the checks add.

use crate::check::Query;
use crate::format::{OwnedAttrs, META_NAME};
use crate::options::{Check, Options};
use proc_macro2::{Ident, Span, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::{Result, Token};
use template_quote::quote;

/// The word that tags the state of the query that `#[announce]` starts.
const TAG: &str = "attr";

const STATE_ERROR: &str = "announce: the state of the attribute query was changed by a check. \
     A check must forward `{ STATE }` unchanged and may only append `attrs(name, ..)`; see the \
     `announce::check` docs";

/// The call of the first check, with the query: the expansion of
/// `#[announce(a, b, ..)]` when there are checks. `ask`, the checks to ask, is not empty:
/// it is `opts.checks`.
///
/// The list is headed by the macro that is called, like a continuation list:
/// `a! { @announce_format "1" @__announce_attrs [ a!, b!, ANNOUNCE::__private::finish! ] { STATE } }`.
pub(crate) fn query(
    opts: &Options,
    attr: &TokenStream,
    item: &TokenStream,
    random: u64,
    ask: &[Check],
) -> TokenStream {
    let announce = opts.announce();
    let lit = syn::LitInt::new(&format!("{}u64", random), Span::call_site());
    let tag = Ident::new(TAG, Span::call_site());
    let paths: Vec<&syn::Path> = ask.iter().map(|c| &c.path).collect();
    // `ask` is not empty: with nothing to ask there is no query (`try_announce`).
    let first = paths.first().expect("a query needs a check");
    let format = crate::format::format_prefix();
    quote! {
        #first ! {
            #format
            @__announce_attrs
            [ #(#paths ! ,)* #announce::__private::finish! ]
            { [ #lit ; #tag ( #attr ) { #item } ] }
        }
    }
}

struct State {
    random: u64,
    attr: TokenStream,
    item: TokenStream,
    owned: OwnedAttrs,
}

impl Parse for State {
    fn parse(input: ParseStream) -> Result<Self> {
        let core;
        syn::bracketed!(core in input);
        let lit: syn::LitInt = core.parse()?;
        core.parse::<Token![;]>()?;
        let tag: Ident = core.parse()?;
        if tag != TAG {
            return Err(syn::Error::new(tag.span(), STATE_ERROR));
        }
        let attr;
        syn::parenthesized!(attr in core);
        let attr: TokenStream = attr.parse()?;
        let item;
        syn::braced!(item in core);
        let item: TokenStream = item.parse()?;
        if !core.is_empty() {
            return Err(core.error(STATE_ERROR));
        }
        let mut owned = OwnedAttrs::new();
        while !input.is_empty() {
            let key: Ident = input
                .parse()
                .map_err(|e| syn::Error::new(e.span(), STATE_ERROR))?;
            if key != META_NAME || !input.peek(syn::token::Paren) {
                return Err(syn::Error::new(key.span(), STATE_ERROR));
            }
            let names;
            syn::parenthesized!(names in input);
            let names = OwnedAttrs::parse_names(names.parse()?)?;
            owned.extend(names.names().iter().cloned());
        }
        Ok(State {
            random: lit.base10_parse()?,
            attr,
            item,
            owned,
        })
    }
}

/// What the hidden macro `finish!` of the `announce` crate does: the end of the
/// attribute query that `#[announce(check, ..)]` sends through its checks (see
/// [`crate::check`] for the protocol).
///
/// `input` is the call's input, `@__announce_attrs [ finish! ] { STATE }` (the
/// list is headed by the macro that is called, `finish!` itself, and has nothing
/// else), where `STATE` is what `#[announce]` wrote and the checks added their
/// `attrs(..)` to. The result is what `#[announce]` expands to without checks: the
/// item with the runner (see `announce::announce`, "Several announcements on one item"),
/// or the item and the capture dummy. The item the compiler sees in the end has no
/// attribute that a check owns; the payload and the checks do.
///
/// Not part of the API: it is the body of the hidden macro `finish!` of `announce-macros`. A
/// library's query ends at that macro (`<crate path>::__private::finish!`, reached through the
/// `announce = ..` option), which calls this. An error comes back as a `compile_error!`
/// invocation; see [`try_finish`] for a [`syn::Error`].
#[doc(hidden)]
pub fn finish(input: TokenStream) -> TokenStream {
    try_finish(input).unwrap_or_else(|e| e.to_compile_error())
}

/// [`finish()`] with the error returned as a [`syn::Error`]. Not part of the API.
#[doc(hidden)]
pub fn try_finish(input: TokenStream) -> Result<TokenStream> {
    let query: Query = syn::parse2(input).map_err(|e| {
        // A version that cannot be read has its own, clear error.
        if crate::format::is_format_error(&e) {
            return e;
        }
        syn::Error::new(
            e.span(),
            format!(
                "announce: `finish!` is the end of the attribute query that `#[announce]` \
                 sends through its checks, and cannot be called by hand ({})",
                e
            ),
        )
    })?;
    // The list is headed by the macro that is called, and `finish!` is the last
    // element: exactly `[ finish! ]`.
    match query.list.0.as_slice() {
        [crate::format::Cont::Bang(_)] => {}
        [] => {
            return Err(syn::Error::new(
                Span::call_site(),
                "announce: the attribute query reached `finish!` with an empty list; the list \
                 starts with the macro that is called, so a check must forward its list \
                 without its own first element, and keep the rest (`[ finish! ]` at the end)",
            ))
        }
        _ => {
            return Err(syn::Error::new(
                Span::call_site(),
                "announce: the attribute query reached `finish!` with elements left in its list \
                 (it must be exactly `[ finish! ]`); a check must forward the list it received \
                 without its own first element",
            ))
        }
    }
    let mut t = crate::timing::Timer::new("finish");
    let state: State = syn::parse2(query.state)?;
    state.owned.check_names()?;
    let opts: Options = syn::parse2(state.attr.clone())?;
    t.step("state");
    // `#[announce]` checked the kind of the item before it started the query; a check
    // could have damaged it since. Its syntax is checked by the capture derive.
    let head = crate::scan::head(&state.item)?;
    t.step("scan");
    // The query is answered, so what the checks own is known: this is where the
    // announcement is made (see `announce_now`).
    Ok(crate::announce_now(
        &opts,
        &state.attr,
        state.item,
        state.random,
        &state.owned,
        &head,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{finish_input, norm, ts, CHK};

    #[test]
    fn finish_without_owned_attributes_emits_what_announce_emits_without_checks() {
        let item = "pub struct S { pub a: u8 }";
        // No other attribute: the item and the capture dummy, as without checks.
        let out = norm(&finish(finish_input(
            "announce=::l::announce,a::check",
            item,
            "",
        )));
        assert!(
            out.starts_with("pubstructS{puba:u8}#[derive(::l::announce::__private::Capture)]"),
            "{}",
            out
        );
        assert!(
            out.contains("#[__announce(7u64;announce=::l::announce,a::check)]"),
            "{}",
            out
        );
        // Another attribute: the runner, which carries the options.
        let out = norm(&finish(finish_input(
            "announce=::l::announce,a::check",
            &format!("#[x] {}", item),
            "",
        )));
        assert_eq!(
            out,
            [
                "#[x]#[::l::announce::__private::__announce_runner(__announce_format_version=\"1\",__announce_sentinel=\"impl\",announce=::l::announce,a::check)]pubstructS{puba:u8}",
                CHK
            ]
            .concat()
        );
    }

    #[test]
    fn finish_with_owned_attributes_leaves_the_item_to_the_capture_derive() {
        let item = "pub struct S { #[my_lib(skip)] pub a: u8 }";
        let out = norm(&finish(finish_input(
            "announce=::l::announce,a::check",
            item,
            "attrs(my_lib) attrs(other, my_lib)",
        )));
        // The item is not emitted here (it would have an attribute no macro knows),
        // only in the dummy that the derive reads, with the owned names in front
        // of the options.
        assert!(
            out.starts_with("#[derive(::l::announce::__private::Capture)]"),
            "{}",
            out
        );
        assert!(
            out.contains("#[__announce(7u64;[my_lib,other];announce=::l::announce,a::check)]"),
            "{}",
            out
        );
        assert_eq!(out.matches("#[my_lib(skip)]").count(), 1, "{}", out);
        // With another attribute there is the runner, which has the names. The attribute
        // that is owned follows it.
        let out = norm(&finish(finish_input(
            "announce=::l::announce,a::check",
            &format!("#[my_lib(on_item)] #[x] {}", item),
            "attrs(my_lib) attrs(other, my_lib)",
        )));
        assert_eq!(
            out,
            [
                "#[x]#[::l::announce::__private::__announce_runner(__announce_format_version=\"1\",__announce_sentinel=\"impl\",__announce_owned(my_lib,other),announce=::l::announce,a::check)]\
                 #[my_lib(on_item)]pubstructS{#[my_lib(skip)]puba:u8}",
                CHK
            ]
            .concat()
        );
    }

    #[test]
    fn finish_reports_a_bad_query() {
        let item = "struct S;";
        let attr = "a::check";
        let err = |ts: TokenStream| try_finish(ts).err().unwrap().to_string();
        // A name that rustc uses.
        let e = err(finish_input(attr, item, "attrs(doc)"));
        assert!(
            e.contains("`doc` cannot be an owned attribute name"),
            "{}",
            e
        );
        // A check that changed the state.
        let e = err(finish_input(attr, item, "other(x)"));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(finish_input(attr, item, "attrs[x]"));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(ts(
            "@__announce_attrs [ f::finish! ] { [7u64; weird (a) { struct S; }] }",
        ));
        assert!(e.contains("was changed by a check"), "{}", e);
        // A list that was not forwarded to the end: a check kept its own head ...
        let e = err(ts(
            "@__announce_attrs [ x!, f::finish! ] { [7u64; attr (a) { struct S; }] }",
        ));
        assert!(e.contains("elements left in its list"), "{}", e);
        // ... or dropped more than that.
        let e = err(ts(
            "@__announce_attrs [] { [7u64; attr (a) { struct S; }] }",
        ));
        assert!(e.contains("with an empty list"), "{}", e);
        let e = err(ts(
            "@__announce_attrs [ #[derive(A)] ] { [7u64; attr (a) { struct S; }] }",
        ));
        assert!(e.contains("elements left in its list"), "{}", e);
        // The list `[ finish! ]`, whatever the path of the macro, is the end.
        try_finish(ts(
            "@__announce_attrs [ x::y! ] { [7u64; attr () { struct S; }] }",
        ))
        .unwrap();
        // Called by hand.
        let e = err(ts("struct S;"));
        assert!(e.contains("cannot be called by hand"), "{}", e);
        // The item is parsed again, with its error.
        assert!(try_finish(finish_input(attr, "fn f() {}", "")).is_err());
    }

    #[test]
    fn finish_reads_the_query_with_the_prefix_and_without_it() {
        let state = |prefix: &str| {
            ts(&format!(
                "{} @__announce_attrs [ ::l::announce::__private::finish! ] {{ [7u64; attr (announce=::l::announce) {{ pub struct S; }}] attrs(a) }}",
                prefix
            ))
        };
        let without = norm(&finish(state("")));
        let with = norm(&finish(state("@announce_format \"1\"")));
        assert!(without.contains("Capture"), "{}", without);
        assert_eq!(without, with);
        // Another version is one error that names both versions; it is not the
        // error of a call by hand.
        let e = try_finish(state("@announce_format \"2\""))
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.starts_with("announce: incompatible wire format: found `@announce_format \"2\"`, expected `@announce_format \"1\"`")
                && !e.contains("cannot be called by hand"),
            "{}",
            e
        );
        // `finish` turns it into a `compile_error!`.
        let out = norm(&finish(state("@announce_format \"2\"")));
        assert!(
            out.starts_with("::core::compile_error!") && out.contains("incompatiblewireformat"),
            "{}",
            out
        );
    }
}
