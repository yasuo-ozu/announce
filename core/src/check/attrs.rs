//! The query that a check answers and the call that it receives.

use crate::format::{format_prefix, parse_format};
use crate::format::{Cont, ContList, OwnedAttrs};
use proc_macro2::{Ident, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::{Result, Token};
use template_quote::quote;

pub(crate) const QUERY_TAG: &str = "__announce_attrs";

/// The query a check receives:
/// `@announce_format "2" @__announce_attrs [ THIS!, NEXT!, .. ] { STATE }`. The prefix is
/// optional when parsing (a query written by hand), and always written by
/// [`answer`](Self::answer).
///
/// Answer it with [`answer`](Self::answer). The [module docs](crate::check#the-query) have
/// the protocol. [`checker`](crate::check::checker) does this for a proc-macro check.
#[derive(Clone, Debug)]
pub struct Query {
    /// The macro being called (the head, the check itself), then the elements still
    /// to be called, in order. The last one is `finish!`.
    pub list: ContList,
    /// The state that travels along. Opaque: pass it on unchanged.
    pub state: TokenStream,
}

impl Parse for Query {
    fn parse(input: ParseStream) -> Result<Self> {
        parse_format(input)?;
        input.parse::<Token![@]>()?;
        let tag: Ident = input.parse()?;
        if tag != QUERY_TAG {
            return Err(syn::Error::new(
                tag.span(),
                format!("announce: expected `@{}`", QUERY_TAG),
            ));
        }
        let list;
        syn::bracketed!(list in input);
        let state;
        syn::braced!(state in input);
        let q = Query {
            list: list.parse()?,
            state: state.parse()?,
        };
        if !input.is_empty() {
            return Err(input.error("announce: unexpected tokens after the attribute query"));
        }
        Ok(q)
    }
}

impl Query {
    /// The call that answers the query for a check that owns the names `owned`. It calls the
    /// element after the head, with the prefix `@announce_format "2"`, the list from there on and
    /// the state plus `attrs(..)` with the names, in the order given (the state unchanged if
    /// `owned` is empty). A repeated name is kept once, and a raw identifier (`r#type`) is its
    /// plain name. A reserved name gives a `compile_error!`, and so does a list that is empty or
    /// has no element after its head.
    pub fn answer(&self, owned: &[Ident]) -> TokenStream {
        let owned = OwnedAttrs::from_idents(owned.iter().cloned());
        if let Err(e) = owned.check_names() {
            return e.to_compile_error();
        }
        let mut it = self.list.0.iter();
        match it.next() {
            Some(Cont::Bang(_)) => {}
            _ => {
                return quote! {
                    ::core::compile_error! { "announce: the list of the attribute query is empty or does not start with a macro: it must start with the macro that is called (this check) and end with `finish!`. A check before this one did not forward its list (without its own first element)" }
                }
            }
        }
        let next = match it.clone().next() {
            Some(c @ Cont::Bang(_)) => c,
            _ => {
                return quote! {
                    ::core::compile_error! { "announce: the attribute query has no macro to call after this check: the list ends with this check, and `finish!` must end it. A check before this one forwarded too little of its list" }
                }
            }
        };
        let rest: ContList = it.cloned().collect();
        let (format, state) = (format_prefix(), &self.state);
        quote! { #next { #format @__announce_attrs #rest { #state #owned } } }
    }
}

/// What a proc-macro check receives: the attribute [`Query`], or its own input
/// (`(ARGS), ITEM`). Both may start with the prefix `@announce_format "2"`.
///
/// [`checker`](crate::check::checker) parses this and answers the query for you.
#[allow(clippy::large_enum_variant)]
pub enum CheckCall {
    /// The query of `#[announce]`: answer it with [`Query::answer`].
    Query(Query),
    /// The check itself.
    Run(crate::check::CheckInput),
}

impl Parse for CheckCall {
    fn parse(input: ParseStream) -> Result<Self> {
        // Both forms may start with `@announce_format "2"`: look behind it.
        let ahead = input.fork();
        parse_format(&ahead)?;
        if ahead.peek(Token![@]) {
            Ok(CheckCall::Query(input.parse()?))
        } else {
            Ok(CheckCall::Run(input.parse()?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::idents;
    use template_quote::ToTokens;

    fn s(ts: impl ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    #[test]
    fn the_query_is_answered_by_calling_the_next_element() {
        let q: Query = syn::parse_quote! {
            @__announce_attrs [ a::check!, b::check!, ::announce::__private::finish! ] { [1u64; attr (x) { struct S; }] }
        };
        assert_eq!(q.list.0.len(), 3);
        let answered = q.answer(&idents(&["a", "c"]));
        assert_eq!(
            s(&answered),
            "b::check!{@announce_format\"2\"@__announce_attrs[b::check!,::announce::__private::finish!]{[1u64;attr(x){structS;}]attrs(a,c)}}"
        );
        assert_eq!(
            s(q.answer(&[])),
            "b::check!{@announce_format\"2\"@__announce_attrs[b::check!,::announce::__private::finish!]{[1u64;attr(x){structS;}]}}"
        );
        // The answer is a query again, headed by the macro it calls.
        let q2: Query = syn::parse2(syn::parse2::<syn::Macro>(answered).unwrap().tokens).unwrap();
        assert_eq!(s(&q2.list), "[b::check!,::announce::__private::finish!]");
        assert_eq!(
            s(q2.answer(&idents(&["b"]))),
            "::announce::__private::finish!{@announce_format\"2\"@__announce_attrs[::announce::__private::finish!]{[1u64;attr(x){structS;}]attrs(a,c)attrs(b)}}"
        );
        let q: Query = syn::parse_quote! {
            @__announce_attrs [ crate::a!, ::x::b!, self::d!, e!, f::finish! ] { st }
        };
        assert_eq!(
            s(q.answer(&[])),
            "::x::b!{@announce_format\"2\"@__announce_attrs[::x::b!,self::d!,e!,f::finish!]{st}}"
        );
        let q: Query = syn::parse_quote! { @__announce_attrs [ a!, a!, f::finish! ] { st } };
        assert_eq!(
            s(q.answer(&[])),
            "a!{@announce_format\"2\"@__announce_attrs[a!,f::finish!]{st}}"
        );
        let q: Query = syn::parse_quote! { @__announce_attrs [ b!, f::finish! ] { st } };
        assert_eq!(
            s(q.answer(&idents(&["a"]))),
            "f::finish!{@announce_format\"2\"@__announce_attrs[f::finish!]{stattrs(a)}}"
        );
    }

    #[test]
    fn a_list_that_does_not_fit_is_an_error_not_a_panic() {
        // Nothing at all: a check before this one dropped the whole list.
        let q: Query = syn::parse_quote! { @__announce_attrs [] { st } };
        let out = s(q.answer(&[]));
        assert!(
            out.contains("compile_error") && out.contains("muststartwiththemacrothatiscalled"),
            "{}",
            out
        );
        let q: Query = syn::parse_quote! { @__announce_attrs [ b::check! ] { st } };
        let out = s(q.answer(&[]));
        assert!(
            out.contains("compile_error") && out.contains("nomacrotocallafterthischeck"),
            "{}",
            out
        );
        // An attribute continuation is not a macro that can be called.
        let q: Query = syn::parse_quote! { @__announce_attrs [ #[derive(A)] ] { st } };
        assert!(s(q.answer(&[])).contains("compile_error"));
        let q: Query = syn::parse_quote! { @__announce_attrs [ b!, #[derive(A)] ] { st } };
        assert!(s(q.answer(&[])).contains("compile_error"));
        let q: Query = syn::parse_quote! { @__announce_attrs [ b!, f::finish! ] { st } };
        let out = s(q.answer(&idents(&["doc"])));
        assert!(
            out.contains("compile_error") && out.contains("cannotbeanownedattributename"),
            "{}",
            out
        );
    }

    #[test]
    fn malformed_queries_are_errors() {
        for bad in [
            quote! { @other [ f! ] { } },
            quote! { @__announce_attrs { } },
            quote! { @__announce_attrs [ f! ] { } extra },
            quote! { (a), struct S; },
        ] {
            assert!(syn::parse2::<Query>(bad).is_err());
        }
    }

    #[test]
    fn a_check_call_is_a_query_or_its_input() {
        let q: CheckCall = syn::parse_quote! { @__announce_attrs [ c!, f! ] { } };
        assert!(matches!(q, CheckCall::Query(_)));
        let r: CheckCall = syn::parse_quote! { (a, b), struct S; };
        match r {
            CheckCall::Run(i) => assert_eq!(s(i.args), "a,b"),
            _ => panic!(),
        }
    }
}
