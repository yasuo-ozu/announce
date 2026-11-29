//! The attribute query round trip of `#[announce(check, ..)]`: the query that
//! `#[announce]` sends through the checks, and `finish`, the macro that ends it.
//!
//! The protocol that the checks see is documented in [`crate::check`].
//! This is the part around it: the state that travels in REST and what
//! `finish` does with it.
//!
//! ```text
//! REST := '{' '[' RANDOM 'u64' ';' 'attr' '(' OPTIONS ')' ']' '}'
//! ```
//!
//! REST is written by `#[announce]` and is read by the checks ([`checker`](crate::check::checker)
//! reads the options in it, to find the arguments of its check) and by `finish`. The item is the
//! one entry of the query, and the checks add their `attrs(..)` to its `META`.

use crate::format::{Cont, Input, OwnedAttrs, META_NAME};
use crate::options::{Check, Options};
use proc_macro2::{Ident, Span, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::{Result, Token};
use template_quote::{quote, ToTokens};

const TAG: &str = "attr";

const STATE_ERROR: &str = "announce: the attribute query was changed by a check. \
     A check must forward the query as it got it (the one entry `NAME! => [..] { ITEM }` and the \
     group after it) and may only add `attrs(name, ..)` to the `META` of the entry; see the \
     `announce::check` docs";

/// The call of the first check, with the query: the expansion of
/// `#[announce(a, b, ..)]` when there are checks. `ask`, the checks to ask, is not empty:
/// it is `opts.checks`. `name` is the name of the item.
///
/// The query is an [`Input`] with one entry. Its list is headed by the macro that is called, like
/// a continuation list:
/// `a! { @announce_format "2" [ a!, b!, ANNOUNCE::__private::finish! ] NAME! => [] { ITEM } { [ RANDOM u64 ; attr ( OPTIONS ) ] } }`.
pub(crate) fn query(
    opts: &Options,
    attr: &TokenStream,
    item: &TokenStream,
    name: &Ident,
    random: u64,
    ask: &[Check],
) -> TokenStream {
    let announce = opts.announce();
    let lit = syn::LitInt::new(&format!("{}u64", random), Span::call_site());
    let tag = Ident::new(TAG, Span::call_site());
    let paths: Vec<&syn::Path> = ask.iter().map(|c| &c.path).collect();
    let first = paths.first().expect("a query needs a check");
    let format = crate::format::format_prefix();
    quote! {
        #first ! {
            #format
            [ #(#paths ! ,)* #announce::__private::finish! ]
            #name ! => [] { #item }
            { [ #lit ; #tag ( #attr ) ] }
        }
    }
}

/// What `#[announce]` wrote in REST of the query.
struct State {
    random: u64,
    attr: TokenStream,
}

impl Parse for State {
    fn parse(input: ParseStream) -> Result<Self> {
        let rest;
        syn::braced!(rest in input);
        if !input.is_empty() {
            return Err(input.error(STATE_ERROR));
        }
        let core;
        syn::bracketed!(core in rest);
        let lit: syn::LitInt = core.parse()?;
        core.parse::<Token![;]>()?;
        let tag: Ident = core.parse()?;
        if tag != TAG {
            return Err(syn::Error::new(tag.span(), STATE_ERROR));
        }
        let attr;
        syn::parenthesized!(attr in core);
        let attr: TokenStream = attr.parse()?;
        if !core.is_empty() {
            return Err(core.error(STATE_ERROR));
        }
        if !rest.is_empty() {
            return Err(rest.error(STATE_ERROR));
        }
        Ok(State {
            random: lit.base10_parse()?,
            attr,
        })
    }
}

/// The arguments of the check that is called now (the head of the list of `query`), as
/// `#[announce]` wrote them in the options in REST: the tokens in the parentheses of
/// `#[announce(my_lib::check(ARGS))]`, empty for a bare path. [`checker`] gives them to the check.
///
/// The list at a check is `[ this!, later checks.., finish! ]`, so the checks from this one to
/// the end of `opts.checks` are all of the list but its last element, and this check is the
/// one at `opts.checks.len() - (list.len() - 1)`. The position tells the check from another
/// one with the same path (`#[announce(c(1), c(2))]`). It is an error if the position is not in
/// the options, or if its path is not the head of the list: a check changed the query.
///
/// [`checker`]: crate::check::checker
pub(crate) fn check_args(query: &Input) -> Result<TokenStream> {
    let changed =
        |why: &str| syn::Error::new(Span::call_site(), format!("{} ({})", STATE_ERROR, why));
    let state: State = syn::parse2(query.rest.clone())?;
    let opts: Options = syn::parse2(state.attr)?;
    let list = &query.list.0;
    let head = match list.first() {
        Some(Cont::Bang(path)) => path,
        _ => return Err(changed("the list does not start with a macro")),
    };
    let check = (opts.checks.len() + 1)
        .checked_sub(list.len())
        .and_then(|index| opts.checks.get(index))
        .ok_or_else(|| changed("the list has more elements than the checks of `#[announce]`"))?;
    let (listed, called) = (check.path.to_token_stream(), head.to_token_stream());
    if crate::tokens::compact(&listed) != crate::tokens::compact(&called) {
        return Err(changed(
            "the macro that is called is not the check at this place of the list of `#[announce]`",
        ));
    }
    Ok(check.args.clone().unwrap_or_default())
}

/// What the hidden macro `finish!` of the `announce` crate does: the end of the
/// attribute query that `#[announce(check, ..)]` sends through its checks (see
/// [`crate::check`] for the protocol).
///
/// `input` is the call's input, `@announce_format "2" [ finish! ] NAME! => [META] { ITEM } REST`
/// (the list is headed by the macro that is called, `finish!` itself, and has nothing else),
/// where `ITEM` is the item, `META` has the `attrs(..)` that the checks added, and `REST` is what
/// `#[announce]` wrote. The result is what `#[announce]` expands to without checks: the
/// item with the runner (see `announce::announce`, "Several announcements on one item"),
/// or the item and the capture dummy. The item the compiler sees in the end has no
/// attribute that a check owns; the payload does.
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
    let query: Input = syn::parse2(input).map_err(|e| {
        // A version that cannot be read has its own, clear error.
        if crate::format::is_format_error(&e) {
            return e;
        }
        // A check wrote a `META` that is no list of elements.
        if e.to_string().starts_with("announce: malformed entry") {
            return syn::Error::new(e.span(), format!("{} ({})", STATE_ERROR, e));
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
        [Cont::Bang(_)] => {}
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
    let entry = match query.entries.as_slice() {
        [entry] => entry,
        _ => return Err(syn::Error::new(Span::call_site(), STATE_ERROR)),
    };
    let state: State = syn::parse2(query.rest.clone())?;
    // The `META` of the entry has `attrs(..)` elements, and nothing else.
    for m in &entry.meta {
        if !m.path.is_ident(META_NAME) || m.args.is_none() {
            return Err(syn::Error::new_spanned(&m.path, STATE_ERROR));
        }
        OwnedAttrs::parse_names(m.args.clone().unwrap_or_default())?;
    }
    let owned = OwnedAttrs::from_idents(entry.owned_attrs());
    owned.check_names()?;
    let opts: Options = syn::parse2(state.attr.clone())?;
    t.step("state");
    // `#[announce]` checked the kind of the item before it started the query; a check
    // could have damaged it since. Its syntax is checked by the capture derive.
    let head = crate::scan::head(&entry.item)?;
    t.step("scan");
    // The query is answered, so what the checks own is known: this is where the
    // announcement is made (see `announce_now`).
    Ok(crate::announce_now(
        &opts,
        &state.attr,
        entry.item.clone(),
        state.random,
        &owned,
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
                "#[x]#[::l::announce::__private::__announce_runner(__announce_format_version=\"2\",__announce_sentinel=\"impl\",announce=::l::announce,a::check)]pubstructS{puba:u8}",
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
            "attrs(my_lib), attrs(other, my_lib)",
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
            "attrs(my_lib), attrs(other, my_lib)",
        )));
        assert_eq!(
            out,
            [
                "#[x]#[::l::announce::__private::__announce_runner(__announce_format_version=\"2\",__announce_sentinel=\"impl\",__announce_owned(my_lib,other),announce=::l::announce,a::check)]\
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
        let e = err(finish_input(attr, item, "attrs(doc)"));
        assert!(
            e.contains("`doc` cannot be an owned attribute name"),
            "{}",
            e
        );
        // A `META` that has anything but `attrs(..)`.
        let e = err(finish_input(attr, item, "other(x)"));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(finish_input(attr, item, "attrs[x]"));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(finish_input(attr, item, "attrs"));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(finish_input(attr, item, "lib::attrs(x)"));
        assert!(e.contains("was changed by a check"), "{}", e);
        // The state that `#[announce]` wrote.
        let e = err(ts(
            "[ f::finish! ] S! => [] { struct S; } { [7u64; weird (a)] }",
        ));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(ts(
            "[ f::finish! ] S! => [] { struct S; } { [7u64; attr (a)] extra }",
        ));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(ts("[ f::finish! ] S! => [] { struct S; } [7u64; attr (a)]"));
        assert!(e.contains("expected curly braces"), "{}", e);
        // One entry: a check dropped it, or added one.
        let e = err(ts("[ f::finish! ] { [7u64; attr (a)] }"));
        assert!(e.contains("was changed by a check"), "{}", e);
        let e = err(ts(
            "[ f::finish! ] S! => [] { struct S; } T! => [] { struct T; } { [7u64; attr (a)] }",
        ));
        assert!(e.contains("was changed by a check"), "{}", e);
        // A list that was not forwarded to the end: a check kept its own head ...
        let e = err(ts(
            "[ x!, f::finish! ] S! => [] { struct S; } { [7u64; attr (a)] }",
        ));
        assert!(e.contains("elements left in its list"), "{}", e);
        // ... or dropped more than that.
        let e = err(ts("[] S! => [] { struct S; } { [7u64; attr (a)] }"));
        assert!(e.contains("with an empty list"), "{}", e);
        let e = err(ts(
            "[ #[derive(A)] ] S! => [] { struct S; } { [7u64; attr (a)] }",
        ));
        assert!(e.contains("elements left in its list"), "{}", e);
        try_finish(ts("[ x::y! ] S! => [] { struct S; } { [7u64; attr ()] }")).unwrap();
        let e = err(ts("struct S;"));
        assert!(e.contains("cannot be called by hand"), "{}", e);
        // The item is parsed again, with its error.
        assert!(try_finish(finish_input(attr, "fn f() {}", "")).is_err());
    }

    #[test]
    fn finish_reads_the_query_with_the_prefix_and_without_it() {
        let state = |prefix: &str| {
            ts(&format!(
                "{} [ ::l::announce::__private::finish! ] S! => [ attrs(a) ] {{ pub struct S; }} {{ [7u64; attr (announce=::l::announce)] }}",
                prefix
            ))
        };
        let without = norm(&finish(state("")));
        let with = norm(&finish(state("@announce_format \"2\"")));
        assert!(without.contains("Capture"), "{}", without);
        assert_eq!(without, with);
        // Another version is one error that names both versions, not the error of a call by hand.
        let e = try_finish(state("@announce_format \"1\""))
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.starts_with("announce: incompatible wire format: found `@announce_format \"1\"`, expected `@announce_format \"2\"`")
                && !e.contains("cannot be called by hand"),
            "{}",
            e
        );
        let out = norm(&finish(state("@announce_format \"1\"")));
        assert!(
            out.starts_with("::core::compile_error!") && out.contains("incompatiblewireformat"),
            "{}",
            out
        );
    }

    #[test]
    fn the_query_is_one_entry_for_the_item_and_the_state_in_rest() {
        let opts: Options =
            syn::parse2(ts("announce = ::l::announce, a::check, b::check")).unwrap();
        let item = ts("pub struct S { pub a: u8 }");
        let name = Ident::new("S", Span::call_site());
        let out = query(
            &opts,
            &ts("announce = ::l::announce"),
            &item,
            &name,
            7,
            &opts.checks,
        );
        assert_eq!(
            norm(&out),
            "a::check!{@announce_format\"2\"[a::check!,b::check!,::l::announce::__private::finish!]S!=>[]{pubstructS{puba:u8}}{[7u64;attr(announce=::l::announce)]}}"
        );
        // It is an `Input`, which `finish!` reads back after the checks have answered.
        let call: syn::Macro = syn::parse2(out).unwrap();
        let input: Input = syn::parse2(call.tokens).unwrap();
        assert!(input.is_attrs_query());
        assert_eq!(input.entries.len(), 1);
        assert_eq!(norm(&input.entries[0].item), "pubstructS{puba:u8}");
        assert_eq!(norm(&input.rest), "{[7u64;attr(announce=::l::announce)]}");
    }

    #[test]
    fn the_answers_of_two_checks_end_in_one_list_of_names() {
        use crate::test_util::idents;
        let again = |call: TokenStream| -> Input {
            syn::parse2(syn::parse2::<syn::Macro>(call).unwrap().tokens).unwrap()
        };
        let q: Input = syn::parse2(ts(
            "@announce_format \"2\" [ a::check!, b::check!, ::l::announce::__private::finish! ] S! => [] { #[my_lib(x)] #[other] pub struct S; } { [7u64; attr (announce=::l::announce,a::check,b::check)] }",
        ))
        .unwrap();
        let second = again(q.answer(&idents(&["my_lib"])));
        let last = second.answer(&idents(&["other", "my_lib"]));
        // `finish!` is called with the list `[ finish! ]` and both answers.
        assert!(
            norm(&last).starts_with("::l::announce::__private::finish!{"),
            "{}",
            norm(&last)
        );
        let out = norm(&finish(syn::parse2::<syn::Macro>(last).unwrap().tokens));
        assert!(
            out.contains("[my_lib,other];announce=::l::announce,a::check,b::check)]"),
            "{}",
            out
        );
        assert!(
            out.starts_with("#[derive(::l::announce::__private::Capture)]"),
            "{}",
            out
        );
    }
}
