//! Running a check: [`checker`] and what it parses, [`CheckInput`].

use crate::check::CheckCall;
use crate::format::{parse_format, OwnedAttrs};
use proc_macro2::{Ident, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Result, Token};

/// Runs a check: the body of a `#[proc_macro]` that runs where an item is announced,
/// and that answers `#[announce]`'s attribute query.
///
/// - `input` is the input of the proc macro: either the attribute query
///   (`[LIST] NAME! => [..] { ITEM } REST`, an [`Input`](crate::format::Input)) or the check's own input,
///   `(ARGS), ITEM` ([`CheckCall`]), each after the prefix `@announce_format "2"` that announce
///   writes.
/// - `attributes` lists the attribute names that the check owns, as identifiers:
///   `#[announce(my_lib::my_check)]` then lets the item carry `#[my_lib]`,
///   `#[my_lib(..)]` and `#[my_lib::..]` attributes. Write them with `syn::parse_quote!(my_lib)`,
///   or with `Ident::new("my_lib", Span::call_site())` or `quote::format_ident!`. A raw
///   identifier (`r#type`) is its plain name. The list may be empty, for a check that
///   owns none: the check still answers the query. See the [module docs](crate::check) for the query,
///   and [what a name matches](crate::check#what-an-owned-name-matches).
/// - `f` is the check itself. It gets the parsed [`CheckInput`] (`args`, `item` with
///   the owned attributes, and `owned_attrs`, the names in `attributes`) and returns the tokens
///   to emit, or a `syn::Error`. A check usually returns nothing, or an `Err`.
///
/// The query is answered with `attributes` ([`Input::answer`](crate::format::Input::answer)) and `f` is not called.
/// For the check's own input, the result is what `f` returns. A `syn::Error` (the
/// input does not parse, a name in `attributes` is reserved (a name
/// that rustc, a standard tool or announce uses), or `f` fails) becomes a `compile_error!`, like in
/// [`callback()`](crate::format::callback). So the result can be returned from the proc macro as it is.
///
/// ```
/// # use announce_core as announce;
/// # use proc_macro2 as proc_macro;
/// /// Rejects `#[my_lib(bad)]`.
/// # const _: &str = stringify! {
/// #[proc_macro]
/// # };
/// pub fn my_check(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
///     let attributes = [syn::parse_quote!(my_lib), syn::parse_quote!(other)];
///     announce::check::checker(input.into(), &attributes, |c| {
///         // `c` is an `announce::check::CheckInput`.
///         for attr in c.owned_attributes() {
///             if attr.path().is_ident("my_lib") && attr.parse_args::<syn::Ident>().map_or(false, |i| i == "bad") {
///                 return Err(syn::Error::new_spanned(&attr, "`bad` is not allowed"));
///             }
///         }
///         Ok(proc_macro2::TokenStream::new())
///     })
///     .into()
/// }
/// #
/// # let ok = my_check(syn::parse_quote! { (), struct S { #[my_lib(skip)] a: u8 } });
/// # assert!(ok.is_empty(), "{}", ok);
/// # let err = my_check(syn::parse_quote! { (), struct S { #[my_lib(bad)] a: u8 } }).to_string();
/// # assert!(err.contains("compile_error") && err.contains("`bad` is not allowed"), "{}", err);
/// ```
///
/// The function can be tested with `proc_macro2` streams, because it does not use the
/// `proc_macro` crate:
///
/// ```
/// # use announce_core as announce;
/// use announce::check::checker;
/// use proc_macro2::TokenStream;
///
/// let run = |input: TokenStream| {
///     checker(input, &[syn::parse_quote!(my_lib)], |c| {
///         match &c.item {
///             syn::Item::Struct(s) if matches!(s.fields, syn::Fields::Unnamed(_)) => {
///                 Err(syn::Error::new_spanned(&s.fields, "tuple structs are not supported"))
///             }
///             _ => Ok(TokenStream::new()),
///         }
///     })
///     .to_string()
/// };
/// // The check itself.
/// assert_eq!(run(syn::parse_quote! { (), struct S { a: u8 } }), "");
/// assert!(run(syn::parse_quote! { (), struct S(u8); }).contains("compile_error"));
/// // The query is answered with the names, and the check is not run.
/// let out = run(syn::parse_quote! {
///     [ me!, next!, ::announce::__private::finish! ] S! => [] { struct S; } { st }
/// });
/// assert!(out.contains("next !") && out.contains("attrs (my_lib)"), "{}", out);
/// ```
pub fn checker(
    input: TokenStream,
    attributes: &[Ident],
    f: impl FnOnce(&mut CheckInput) -> Result<TokenStream>,
) -> TokenStream {
    let run = || -> Result<TokenStream> {
        match syn::parse2::<CheckCall>(input)? {
            // `answer` reports a reserved name where the check answers.
            CheckCall::Query(q) => Ok(q.answer(attributes)),
            CheckCall::Run(c) => {
                let owned = OwnedAttrs::from_idents(attributes.iter().cloned());
                owned.check_names()?;
                f(&mut c.with_owned(owned))
            }
        }
    };
    run().unwrap_or_else(|e| e.to_compile_error())
}

/// What a check receives: `(ARGS), ITEM`, after the prefix `@announce_format "2"` when
/// announce calls the check (a call by hand has no prefix, and parses as well).
///
/// The item has its `#[cfg]` evaluated, and it still has the attributes that the
/// checks own ([what a name matches](crate::check#what-an-owned-name-matches)), so the check can
/// validate them. [`checker`] parses
/// this and also answers the attribute query. Parsing a `CheckInput` by hand fails
/// with an error that says so when `#[announce]` sends the query.
///
/// [`owned_attributes`](Self::owned_attributes) gives the owned attributes of the item in source
/// order. Read what they contain with syn: `Attribute::parse_nested_meta` reads a list such as
/// `#[my_lib(rename = "x", skip)]`. To know which field an attribute is on, walk
/// [`item`](Self::item) instead.
///
/// ```
/// # use announce_core as announce;
/// # use proc_macro2 as proc_macro;
/// /// Takes `#[my_lib(rename = "..")]` and `#[my_lib(skip)]`.
/// # const _: &str = stringify! {
/// #[proc_macro]
/// # };
/// pub fn my_check(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
///     announce::check::checker(input.into(), &[syn::parse_quote!(my_lib)], |c| {
///         // `c.owned_attrs` is `[my_lib]`, the names given above.
///         for attr in c.owned_attributes() {
///             attr.parse_nested_meta(|meta| {
///                 if meta.path.is_ident("rename") {
///                     let name: syn::LitStr = meta.value()?.parse()?;
///                     if name.value().is_empty() {
///                         return Err(syn::Error::new_spanned(name, "the name is empty"));
///                     }
///                     Ok(())
///                 } else if meta.path.is_ident("skip") {
///                     Ok(())
///                 } else {
///                     Err(meta.error("expected `rename = \"..\"` or `skip`"))
///                 }
///             })?;
///         }
///         Ok(proc_macro2::TokenStream::new())
///     })
///     .into()
/// }
/// #
/// # let run = |input: proc_macro::TokenStream| my_check(input).to_string();
/// # let ok = run(syn::parse_quote! { (), struct S { #[my_lib(rename = "b", skip)] a: u8 } });
/// # assert_eq!(ok, "");
/// # let empty = run(syn::parse_quote! { (), struct S { #[my_lib(rename = "")] a: u8 } });
/// # assert!(empty.contains("the name is empty"), "{}", empty);
/// # let unknown = run(syn::parse_quote! { (), struct S { #[my_lib(oops)] a: u8 } });
/// # assert!(unknown.contains("expected `rename"), "{}", unknown);
/// ```
pub struct CheckInput {
    /// The check's arguments, `(ARGS)`.
    pub args: TokenStream,
    /// The cfg-evaluated item, with the owned attributes.
    pub item: syn::Item,
    /// The names of the attributes that the check owns: the `attributes` given to
    /// [`checker`], in that order (a repeated name once, a raw identifier as its plain name).
    /// An attribute is owned when the first name of its path is one of them
    /// ([what a name matches](crate::check#what-an-owned-name-matches)). Empty when the input
    /// was parsed by hand.
    pub owned_attrs: Vec<Ident>,
}

impl CheckInput {
    pub(crate) fn with_owned(mut self, owned: OwnedAttrs) -> Self {
        self.owned_attrs = owned.names().to_vec();
        self
    }

    /// The owned attributes in the item, in source order: what the check validates.
    pub fn owned_attributes(&self) -> Vec<Attribute> {
        OwnedAttrs::from_idents(self.owned_attrs.iter().cloned()).find(&self.item)
    }

    /// Whether `attr` is owned by the check: the first name of its path, without a leading `::`,
    /// is one of [`owned_attrs`](Self::owned_attrs). It is the rule by which `#[announce]` removes
    /// the attributes ([what an owned name matches](crate::check#what-an-owned-name-matches)). Use
    /// it to test an attribute where it is written, for example on the item or on one field.
    ///
    /// ```
    /// # use announce_core as announce;
    /// # use proc_macro2::TokenStream;
    /// let run = |input: TokenStream| {
    ///     announce::check::checker(input, &[syn::parse_quote!(my_lib)], |c| {
    ///         // `#[my_lib(..)]` marks a field, not the struct.
    ///         if let syn::Item::Struct(s) = &c.item {
    ///             if let Some(attr) = s.attrs.iter().find(|a| c.owns(a)) {
    ///                 return Err(syn::Error::new_spanned(attr, "`#[my_lib]` marks a field"));
    ///             }
    ///         }
    ///         Ok(TokenStream::new())
    ///     })
    ///     .to_string()
    /// };
    /// assert_eq!(run(syn::parse_quote! { (), struct S { #[my_lib(skip)] a: u8 } }), "");
    /// let err = run(syn::parse_quote! { (), #[my_lib(skip)] struct S { a: u8 } });
    /// assert!(err.contains("marks a field"), "{}", err);
    /// ```
    pub fn owns(&self, attr: &Attribute) -> bool {
        OwnedAttrs::from_idents(self.owned_attrs.iter().cloned()).owns(attr)
    }
}

impl Parse for CheckInput {
    fn parse(input: ParseStream) -> Result<Self> {
        parse_format(input)?;
        if input.peek(syn::token::Bracket) {
            return Err(input.error(
                "announce: this check received the attribute query that `#[announce]` sends \
                 first, and does not answer it. Run the check with \
                 `announce::check::checker`, or parse `announce::check::CheckCall` and answer \
                 the query with `Input::answer` (a `macro_rules!` check needs one more arm); \
                 every check must answer. See the `announce::check` docs",
            ));
        }
        let content;
        syn::parenthesized!(content in input);
        let args = content.parse()?;
        input.parse::<Token![,]>()?;
        Ok(CheckInput {
            args,
            item: input.parse()?,
            owned_attrs: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::s;
    use proc_macro2::Span;
    use syn::parse_quote;
    use template_quote::quote;

    #[test]
    fn owns_is_the_rule_that_removes_the_attributes() {
        let c: CheckInput = parse_quote! { (), struct S; };
        assert!(!c.owns(&parse_quote!(#[my_lib])));
        let c = c.with_owned(OwnedAttrs::from_idents([parse_quote!(my_lib)]));
        for (attr, owned) in [
            (quote!(#[my_lib]), true),
            (quote!(#[my_lib(skip)]), true),
            (quote!(#[my_lib = 1]), true),
            (quote!(#[my_lib::tag]), true),
            (quote!(#[r#my_lib]), true),
            (quote!(#[::my_lib::tag]), false),
            (quote!(#[a::my_lib]), false),
            (quote!(#[my_libs]), false),
            (quote!(#[doc = "x"]), false),
        ] {
            let attr: Attribute = syn::parse::Parser::parse2(Attribute::parse_outer, attr.clone())
                .unwrap()
                .remove(0);
            assert_eq!(c.owns(&attr), owned, "{}", s(&attr));
        }
    }

    /// The query that `b::check!` gets from `a::check!`.
    fn query() -> TokenStream {
        template_quote::quote! {
            [ a::check!, b::check!, f::__private::finish! ] S! => [] { struct S; } { st }
        }
    }

    #[test]
    fn check_input_reports_the_query_it_does_not_answer() {
        let e = syn::parse2::<CheckInput>(query())
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.contains("does not answer it") && e.contains("announce::check::checker`"),
            "{}",
            e
        );
        let ok: CheckInput = syn::parse_quote! { (x, y), struct S; };
        assert!(ok.owned_attrs.is_empty() && ok.owned_attributes().is_empty());
        let ok = ok.with_owned(OwnedAttrs::from_idents([parse_quote!(a)]));
        assert!(ok.owned_attrs.iter().any(|name| name == "a"));
    }

    #[test]
    fn check_answers_the_query_without_running_the_closure() {
        let mut ran = false;
        let out = checker(
            query(),
            &[parse_quote!(my_lib), parse_quote!(other)],
            |_| {
                ran = true;
                Ok(TokenStream::new())
            },
        );
        assert!(!ran);
        assert_eq!(
            s(out),
            "b::check!{@announce_format\"2\"[b::check!,f::__private::finish!]S!=>[attrs(my_lib,other),]{structS;}{st}}"
        );
        let out = checker(query(), &[], |_| panic!("the query is not a call"));
        assert_eq!(
            s(out),
            "b::check!{@announce_format\"2\"[b::check!,f::__private::finish!]S!=>[]{structS;}{st}}"
        );
        // A raw identifier is its plain name, also when it comes first, and a repeated name
        // is kept once, in the order of first use.
        let plain_type = Ident::new("type", Span::call_site());
        let out = checker(
            query(),
            &[
                parse_quote!(r#type),
                plain_type,
                parse_quote!(a),
                parse_quote!(r#a),
            ],
            |_| unreachable!(),
        );
        assert_eq!(
            s(out),
            "b::check!{@announce_format\"2\"[b::check!,f::__private::finish!]S!=>[attrs(type,a),]{structS;}{st}}"
        );
        let out = checker(query(), &[parse_quote!(r#type)], |_| unreachable!());
        assert_eq!(
            s(out),
            "b::check!{@announce_format\"2\"[b::check!,f::__private::finish!]S!=>[attrs(type),]{structS;}{st}}"
        );
        // The answer of `Input::answer` is kept as is: a list that does not fit is a compile error.
        let out = s(checker(
            syn::parse_quote! { [ a::check! ] S! => [] { struct S; } { st } },
            &[],
            |_| unreachable!(),
        ));
        assert!(out.contains("compile_error") && out.contains("nomacrotocallafterthischeck"));
        // A call that is neither the check's own input nor the query.
        let out = s(checker(
            syn::parse_quote! { (expr) [ a::check!, b::check! ] S! => [] { struct S; } },
            &[],
            |_| unreachable!(),
        ));
        assert!(
            out.contains("compile_error") && out.contains("neitheritsowninput"),
            "{}",
            out
        );
    }

    #[test]
    fn check_runs_the_closure_with_the_owned_names() {
        let mut seen = None;
        let out = checker(
            syn::parse_quote! { (x, y), #[my_lib(a)] struct S { #[other] a: u8, #[kept] b: u8 } },
            &[parse_quote!(my_lib), parse_quote!(other)],
            |c| {
                seen = Some((
                    s(&c.args),
                    s(&c.item),
                    c.owned_attrs
                        .iter()
                        .map(|n| n.to_string())
                        .collect::<Vec<String>>(),
                    c.owned_attributes().len(),
                ));
                Ok(quote! { pub const SEEN: u8 = 1; })
            },
        );
        assert_eq!(s(out), "pubconstSEEN:u8=1;");
        let (args, item, owned, found) = seen.unwrap();
        assert_eq!(args, "x,y");
        assert!(
            item.starts_with("#[my_lib(a)]structS{#[other]a:u8"),
            "{}",
            item
        );
        assert_eq!(owned, ["my_lib", "other"]);
        assert_eq!(found, 2);
        let out = checker(syn::parse_quote! { (), struct S; }, &[], |c| {
            assert!(c.owned_attrs.is_empty());
            c.args = quote! { changed };
            Ok(c.args.clone())
        });
        assert_eq!(s(out), "changed");
    }

    #[test]
    fn check_turns_errors_into_compile_errors() {
        let out = s(checker(
            syn::parse_quote! { (), struct S(u8); },
            &[],
            |c| match &c.item {
                syn::Item::Struct(it) => Err(syn::Error::new_spanned(&it.fields, "no tuples")),
                _ => Ok(TokenStream::new()),
            },
        ));
        assert_eq!(out, "::core::compile_error!{\"notuples\"}");
        // An input that is neither the query nor `(ARGS), ITEM`.
        let mut ran = false;
        let out = s(checker(syn::parse_quote! { not a check call }, &[], |_| {
            ran = true;
            Ok(TokenStream::new())
        }));
        assert!(!ran && out.contains("compile_error"), "{}", out);
        for input in [
            syn::parse_quote! { [ a!, f::__private::finish! ] S! => [] { struct S; } { st } },
            syn::parse_quote! { (), struct S; },
        ] {
            let out = s(checker(
                input,
                &[parse_quote!(my_lib), parse_quote!(doc)],
                |_| unreachable!(),
            ));
            assert!(
                out.contains("compile_error") && out.contains("`doc`cannotbeanownedattributename"),
                "{}",
                out
            );
        }
        // A raw identifier is its plain name: `r#doc` is `doc`, which is reserved.
        let out = s(checker(
            syn::parse_quote! { (), struct S; },
            &[parse_quote!(r#doc)],
            |_| unreachable!(),
        ));
        assert!(
            out.contains("compile_error") && out.contains("`doc`cannotbeanownedattributename"),
            "{}",
            out
        );
    }
}
