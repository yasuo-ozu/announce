//! Running a check: [`checker`] and what it gives to the check, [`CheckInput`].

use crate::check::finish;
use crate::format::{is_format_error, Input, OwnedAttrs};
use proc_macro2::{Ident, TokenStream};
use syn::{Attribute, Result};

/// Runs a check: the body of a `#[proc_macro]` that `#[announce]` calls where an item is
/// defined. It answers the attribute query and runs the check, in one call.
///
/// - `input` is the input of the proc macro: the attribute query that `#[announce]` sends
///   (`[LIST] NAME! => [..] { ITEM } REST`, an [`Input`](crate::format::Input)), after the prefix
///   `@announce_format "2"` that announce writes. It is the only call that a check gets.
/// - `attributes` lists the attribute names that the check owns, as identifiers:
///   `#[announce(my_lib::my_check)]` then lets the item carry `#[my_lib]`,
///   `#[my_lib(..)]` and `#[my_lib::..]` attributes. Write them with `syn::parse_quote!(my_lib)`,
///   or with `Ident::new("my_lib", Span::call_site())` or `quote::format_ident!`. A raw
///   identifier (`r#type`) is its plain name. The list may be empty, for a check that
///   owns none: the check still answers the query. See the [module docs](crate::check) for the query,
///   and [what a name matches](crate::check#what-an-owned-name-matches).
/// - `f` is the check itself. It gets the [`CheckInput`] (`args`, the `item` as written with
///   the owned attributes, and `owned_attrs`, the names in `attributes`) and returns the tokens
///   to emit, or a `syn::Error`. A check usually returns nothing, or an `Err`.
///
/// The result is what `f` returns (a `syn::Error` of `f` is a `compile_error!`, like in
/// [`callback()`](crate::format::callback)), then the answer to the query
/// ([`Input::answer`](crate::format::Input::answer)): the call of the next element of the list,
/// with the owned names added to the entry. So the query goes on whether the check fails or not:
/// the item and its trampoline are emitted, and the error of the check is the only one. The result
/// can be returned from the proc macro as it is.
///
/// `args` is what the definer wrote as `#[announce(my_lib::my_check(ARGS))]`, empty for a bare
/// path. `checker` reads it from the options that `#[announce]` put in the query, by the place of
/// the check in the list, so `#[announce(c(1), c(2))]` runs `c` once with `1` and once with `2`.
///
/// Nothing runs, and the result is a `compile_error!` alone (the chain stops), when the answer
/// cannot be made (`input` is not the query, the list or the entry does not fit, a name in
/// `attributes` is reserved: a name that rustc, a standard tool or announce uses) or when the
/// options in the query were changed by a check. An item that syn cannot parse is not given to
/// `f`: the derive that makes the trampoline reports its syntax error.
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
/// # // The input of `my_check!` when `#[announce(my_check)]` is on `item`: the query.
/// # let query = |item: &str| {
/// #     let call = announce::announce("my_check".parse().unwrap(), item.parse().unwrap());
/// #     syn::parse2::<syn::Macro>(call).unwrap().tokens
/// # };
/// # let ok = my_check(query("struct S { #[my_lib(skip)] a: u8 }")).to_string();
/// # assert!(ok.starts_with(":: announce :: __private :: finish !"), "{}", ok);
/// # // The error comes first. The query goes on after it.
/// # let err = my_check(query("struct S { #[my_lib(bad)] a: u8 }")).to_string();
/// # assert!(err.starts_with(":: core :: compile_error !"), "{}", err);
/// # assert!(err.contains("`bad` is not allowed") && err.contains("finish !"), "{}", err);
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
/// // What `#[announce(my_check(args))]` on `item` calls `my_check!` with.
/// let query = |item: &str| -> TokenStream {
///     let call = announce::announce("my_check(args)".parse().unwrap(), item.parse().unwrap());
///     syn::parse2::<syn::Macro>(call).unwrap().tokens
/// };
/// let run = |item: &str| {
///     checker(query(item), &[syn::parse_quote!(my_lib)], |c| {
///         assert_eq!(c.args.to_string(), "args");
///         match &c.item {
///             syn::Item::Struct(s) if matches!(s.fields, syn::Fields::Unnamed(_)) => {
///                 Err(syn::Error::new_spanned(&s.fields, "tuple structs are not supported"))
///             }
///             _ => Ok(TokenStream::new()),
///         }
///     })
///     .to_string()
/// };
/// // The result is the answer to the query: the next call, `finish!`, with the owned names.
/// let ok = run("struct S { a: u8 }");
/// assert!(ok.starts_with(":: announce :: __private :: finish !"), "{}", ok);
/// assert!(ok.contains("attrs (my_lib)") && !ok.contains("compile_error"), "{}", ok);
/// // The error of the check comes before the answer, which is still there.
/// let err = run("struct S(u8);");
/// assert!(err.starts_with(":: core :: compile_error !") && err.contains("finish !"), "{}", err);
/// ```
pub fn checker(
    input: TokenStream,
    attributes: &[Ident],
    f: impl FnOnce(&mut CheckInput) -> Result<TokenStream>,
) -> TokenStream {
    let run = || -> Result<TokenStream> {
        let query = parse_query(input)?;
        // The answer first: it reports a reserved name, and a list or an entry that does not
        // fit, and then nothing runs.
        let answer = query.try_answer(attributes)?;
        let args = finish::check_args(&query)?;
        let mut out = TokenStream::new();
        // The item that `#[announce]` got. One that syn cannot parse is left to the derive that
        // makes the trampoline, which reports it once.
        if let Some(Ok(item)) = query.entries.first().map(|entry| entry.item()) {
            let owned = OwnedAttrs::from_idents(attributes.iter().cloned());
            let mut input = CheckInput::new(args, item, &owned);
            out.extend([f(&mut input).unwrap_or_else(|e| e.to_compile_error())]);
        }
        // The query goes on, whatever the check says.
        out.extend([answer]);
        Ok(out)
    };
    run().unwrap_or_else(|e| e.to_compile_error())
}

/// The input of a check as the attribute query. An input that is not one (a check that
/// `#[announce]` did not call) has an error that says so.
fn parse_query(input: TokenStream) -> Result<Input> {
    syn::parse2(input).map_err(|e| {
        // A version that cannot be read has its own, clear error.
        if is_format_error(&e) {
            return e;
        }
        syn::Error::new(
            e.span(),
            format!(
                "announce: this check received something that is not the attribute query that \
                 `#[announce]` sends to its checks, the only call that a check gets ({}). \
                 `#[announce(..)]` calls a check, which cannot be called by hand; see the \
                 `announce::check` docs",
                e
            ),
        )
    })
}

/// What a check receives: the arguments of the check and the item, as `#[announce]` got
/// them. [`checker`] makes it from the attribute query and gives it to the check.
///
/// The item is as it was written, with the attributes that the checks own
/// ([what a name matches](crate::check#what-an-owned-name-matches)), so the check can validate
/// them. It is before the `#[cfg]` and `#[cfg_attr]` inside the item are evaluated (rustc
/// evaluates the ones on the item itself before `#[announce]` expands), and before the attribute
/// macros below `#[announce]` expand: the check sees the attributes of those macros, and the
/// fields that a `#[cfg]` removes, with their owned attributes. Its doc attributes are there,
/// too.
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
/// # let run = |item: &str| {
/// #     let call = announce::announce("my_check".parse().unwrap(), item.parse().unwrap());
/// #     let query = syn::parse2::<syn::Macro>(call).unwrap().tokens;
/// #     my_check(query).to_string()
/// # };
/// # let ok = run("struct S { #[my_lib(rename = \"b\", skip)] a: u8 }");
/// # assert!(!ok.contains("compile_error"), "{}", ok);
/// # let empty = run("struct S { #[my_lib(rename = \"\")] a: u8 }");
/// # assert!(empty.contains("the name is empty"), "{}", empty);
/// # let unknown = run("struct S { #[my_lib(oops)] a: u8 }");
/// # assert!(unknown.contains("expected `rename"), "{}", unknown);
/// ```
pub struct CheckInput {
    /// The check's arguments: what the definer wrote as `#[announce(my_lib::check(ARGS))]`
    /// (empty for a bare path).
    pub args: TokenStream,
    /// The item as `#[announce]` got it, with the owned attributes: the `#[cfg]` inside it is
    /// not evaluated, and the attribute macros below `#[announce]` have not expanded.
    pub item: syn::Item,
    /// The names of the attributes that the check owns: the `attributes` given to
    /// [`checker`], in that order (a repeated name once, a raw identifier as its plain name).
    /// An attribute is owned when the first name of its path is one of them
    /// ([what a name matches](crate::check#what-an-owned-name-matches)).
    pub owned_attrs: Vec<Ident>,
}

impl CheckInput {
    pub(crate) fn new(args: TokenStream, item: syn::Item, owned: &OwnedAttrs) -> Self {
        CheckInput {
            args,
            item,
            owned_attrs: owned.names().to_vec(),
        }
    }

    /// The owned attributes in the item, in source order: what the check validates.
    pub fn owned_attributes(&self) -> Vec<Attribute> {
        OwnedAttrs::from_idents(self.owned_attrs.iter().cloned()).find(&self.item)
    }
}

/// Whether `attr` is owned by one of the names in `owned`: the first name of its path, without a
/// leading `::`, is one of them. It is the rule by which `#[announce]` removes the attributes
/// ([what an owned name matches](crate::check#what-an-owned-name-matches)). Use it to test an
/// attribute where it is written, for example on the item or on one field: a check passes
/// [`CheckInput::owned_attrs`], a callback
/// [`Entry::owned_attrs()`](crate::format::Entry::owned_attrs).
///
/// ```
/// # use announce_core as announce;
/// # use proc_macro2::TokenStream;
/// use announce::check::owns;
///
/// let run = |item: &str| {
///     let call = announce::announce("my_check".parse().unwrap(), item.parse().unwrap());
///     let query = syn::parse2::<syn::Macro>(call).unwrap().tokens;
///     announce::check::checker(query, &[syn::parse_quote!(my_lib)], |c| {
///         // `#[my_lib(..)]` marks a field, not the struct.
///         if let syn::Item::Struct(s) = &c.item {
///             if let Some(attr) = s.attrs.iter().find(|a| owns(&c.owned_attrs, a)) {
///                 return Err(syn::Error::new_spanned(attr, "`#[my_lib]` marks a field"));
///             }
///         }
///         Ok(TokenStream::new())
///     })
///     .to_string()
/// };
/// assert!(!run("struct S { #[my_lib(skip)] a: u8 }").contains("compile_error"));
/// let err = run("#[my_lib(skip)] struct S { a: u8 }");
/// assert!(err.contains("marks a field"), "{}", err);
/// ```
pub fn owns(owned: &[Ident], attr: &Attribute) -> bool {
    OwnedAttrs::from_idents(owned.iter().cloned()).owns(attr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{s, ts};
    use proc_macro2::{Span, TokenTree};
    use syn::parse_quote;
    use template_quote::quote;

    #[test]
    fn owns_is_the_rule_that_removes_the_attributes() {
        assert!(!owns(&[], &parse_quote!(#[my_lib])));
        let names: [Ident; 1] = [parse_quote!(my_lib)];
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
            assert_eq!(owns(&names, &attr), owned, "{}", s(&attr));
        }
    }

    /// The input of the last call in `out`: a check that is called with `call! { INPUT }`.
    fn input_of(out: TokenStream) -> TokenStream {
        match out.into_iter().last() {
            Some(TokenTree::Group(g)) => g.stream(),
            other => panic!("not a call: {:?}", other),
        }
    }

    /// What `#[announce(ATTR)]` on `item` calls its first check with: the query that
    /// `#[announce]` writes, with the random number `7`. The path of `announce` is `::l::announce`.
    fn query(attr: &str, item: &str) -> TokenStream {
        query_of(ts(item), attr)
    }

    /// [`query`] for an item that is already tokens.
    fn query_of(item: TokenStream, attr: &str) -> TokenStream {
        fixed_random(input_of(crate::announce(
            ts(&format!("announce = ::l::announce, {}", attr)),
            item,
        )))
    }

    /// `ts` with the random number of `#[announce]` (the `u64` literal in REST) written as `7u64`.
    fn fixed_random(ts: TokenStream) -> TokenStream {
        ts.into_iter()
            .map(|tt| match tt {
                TokenTree::Group(g) => TokenTree::Group(proc_macro2::Group::new(
                    g.delimiter(),
                    fixed_random(g.stream()),
                )),
                TokenTree::Literal(l) if l.to_string().ends_with("u64") => {
                    TokenTree::Literal(proc_macro2::Literal::u64_suffixed(7))
                }
                other => other,
            })
            .collect()
    }

    /// A query written by hand: the `list` (with the `finish!` of `::l::announce`, which is
    /// added), the `META` of the entry, and the options in REST.
    fn by_hand(list: &str, meta: &str, item: &str, options: &str) -> TokenStream {
        ts(&format!(
            "@announce_format \"2\" [ {} ::l::announce::__private::finish! ] S! => [ {} ] {{ {} }} \
             {{ [7u64; attr (announce = ::l::announce, {})] }}",
            list, meta, item, options
        ))
    }

    /// The error that `checker` returns for `input`, with the closure that must not run.
    fn error_of(input: TokenStream, owned: &[Ident]) -> String {
        let out = s(checker(input, owned, |_| {
            unreachable!("the check must not run")
        }));
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        out
    }

    const STATE: &str = "waschangedbyacheck";

    #[test]
    fn check_input_has_the_names_that_the_check_owns() {
        let item: syn::Item = parse_quote!(
            struct S {
                #[a]
                x: u8,
            }
        );
        let input = CheckInput::new(
            quote! { x, y },
            item,
            &OwnedAttrs::from_idents([parse_quote!(a), parse_quote!(r#a), parse_quote!(b)]),
        );
        assert_eq!(s(&input.args), "x,y");
        let names: Vec<String> = input.owned_attrs.iter().map(|n| n.to_string()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(input.owned_attributes().len(), 1);
        let none = CheckInput::new(
            quote! {},
            parse_quote!(
                struct S;
            ),
            &OwnedAttrs::new(),
        );
        assert!(none.owned_attrs.is_empty() && none.owned_attributes().is_empty());
    }

    #[test]
    fn checker_answers_the_query_and_runs_the_closure_once_with_its_args() {
        let seen = std::cell::RefCell::new(Vec::new());
        let run = |input: TokenStream| {
            let mut count = 0;
            let out = checker(input, &[parse_quote!(my_lib)], |c| {
                count += 1;
                seen.borrow_mut().push(s(&c.args));
                Ok(quote! { pub const RAN: u8 = 1; })
            });
            assert_eq!(count, 1);
            out
        };
        // Two checks with the same path and different arguments, and one with another path.
        let out = run(query("c(1), c(2), d::c(1, x)", "struct S;"));
        // What the check emits, then the call of the next check, with the owned names.
        assert!(
            s(&out).starts_with("pubconstRAN:u8=1;c!{@announce_format\"2\"[c!,d::c!,::l::announce::__private::finish!]S!=>[attrs(my_lib),]{structS;}"),
            "{}",
            s(&out)
        );
        let out = run(input_of(out));
        let out = run(input_of(out));
        assert!(
            s(&out).contains("::l::announce::__private::finish!{@announce_format\"2\"[::l::announce::__private::finish!]S!=>[attrs(my_lib),attrs(my_lib),attrs(my_lib),]"),
            "{}",
            s(&out)
        );
        assert_eq!(*seen.borrow(), ["1", "2", "1,x"]);
        // A bare path has no arguments.
        seen.borrow_mut().clear();
        run(query("c", "struct S;"));
        assert_eq!(*seen.borrow(), [""]);
        // The same check twice, with the same arguments.
        seen.borrow_mut().clear();
        let out = run(query("c(a), c(a)", "struct S;"));
        run(input_of(out));
        assert_eq!(*seen.borrow(), ["a", "a"]);
    }

    #[test]
    fn the_checks_run_once_each_and_the_chain_ends_in_one_announcement() {
        let item = "pub struct S { #[my_lib] pub a: u8 }";
        let names = [parse_quote!(my_lib)];
        let first = checker(query("c(1), c(2)", item), &names, |_| {
            Ok(quote! { pub const A: u8 = 1; })
        });
        let second = checker(input_of(first.clone()), &[], |_| {
            Ok(quote! { pub const B: u8 = 2; })
        });
        assert!(s(&first).starts_with("pubconstA:u8=1;c!{"), "{}", s(&first));
        assert!(
            s(&second).starts_with("pubconstB:u8=2;::l::announce::__private::finish!{"),
            "{}",
            s(&second)
        );
        // `finish!` makes the announcement, and no call of a check is left in it.
        let end = s(crate::finish(input_of(second)));
        assert!(
            end.starts_with("#[derive(::l::announce::__private::Capture)]")
                && end.contains("#[__announce(7u64;[my_lib];announce=::l::announce,c(1),c(2))]")
                && !end.contains("c!"),
            "{}",
            end
        );
    }

    #[test]
    fn the_error_of_the_closure_comes_before_the_query_goes_on() {
        let out = checker(
            query("c(x), d", "struct S(u8);"),
            &[parse_quote!(my_lib)],
            |c| match &c.item {
                syn::Item::Struct(it) => Err(syn::Error::new_spanned(
                    &it.fields,
                    format!("no tuples ({})", c.args),
                )),
                _ => Ok(TokenStream::new()),
            },
        );
        // The error, and then the call of the next check, as if the closure had succeeded.
        assert_eq!(
            s(&out),
            "::core::compile_error!{\"notuples(x)\"}d!{@announce_format\"2\"[d!,::l::announce::__private::finish!]S!=>[attrs(my_lib),]{structS(u8);}{[7u64;attr(announce=::l::announce,c(x),d)]}}"
        );
        // So the next check gets the query and the chain reaches `finish!`.
        let out = checker(input_of(out), &[], |_| Ok(TokenStream::new()));
        assert!(
            s(&out).starts_with("::l::announce::__private::finish!{"),
            "{}",
            s(&out)
        );
    }

    #[test]
    fn the_item_is_as_it_was_written() {
        let mut seen = None;
        let out = checker(
            query(
                "c(x, y)",
                "#[derive(Debug)] #[my_lib(a)] /// docs\n struct S { #[cfg(no)] #[other] a: u8, #[kept] b: u8 }",
            ),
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
        assert!(s(&out).starts_with("pubconstSEEN:u8=1;"), "{}", s(&out));
        let (args, item, owned, found) = seen.unwrap();
        assert_eq!(args, "x,y");
        // The `#[cfg]` is not evaluated, nor the derive expanded, and the docs and the
        // owned attributes of the fields the `#[cfg]` removes are there.
        assert_eq!(
            item,
            "#[derive(Debug)]#[my_lib(a)]#[doc=\"docs\"]structS{#[cfg(no)]#[other]a:u8,#[kept]b:u8}"
        );
        assert_eq!(owned, ["my_lib", "other"]);
        assert_eq!(found, 2);
        // The closure may change what it got.
        let out = checker(query("c", "struct S;"), &[], |c| {
            assert!(c.owned_attrs.is_empty());
            c.args = quote! { changed };
            Ok(c.args.clone())
        });
        assert!(s(&out).starts_with("changed"), "{}", s(&out));
    }

    #[test]
    fn the_item_has_the_parentheses_that_a_fragment_group_stands_for() {
        // The groups without delimiters of a `macro_rules!` fragment do not survive the query:
        // `#[announce]` writes the parentheses they stand for, and the item that the check
        // parses has them.
        let group = proc_macro2::Group::new(proc_macro2::Delimiter::None, quote! { dyn A + B });
        let item = quote! { pub type T = &'static #group; };
        let input = query_of(item, "c");
        let mut seen = None;
        checker(input, &[], |c| {
            seen = Some(s(&c.item));
            Ok(TokenStream::new())
        });
        assert_eq!(seen.unwrap(), "pubtypeT=&'static(dynA+B);");
    }

    #[test]
    fn checker_answers_with_the_owned_names() {
        let ran = std::cell::Cell::new(0);
        let run = |input: TokenStream, names: &[Ident]| {
            s(checker(input, names, |_| {
                ran.set(ran.get() + 1);
                Ok(TokenStream::new())
            }))
        };
        let head = "b!{@announce_format\"2\"[b!,::l::announce::__private::finish!]S!=>";
        let tail = "{structS;}{[7u64;attr(announce=::l::announce,a,b)]}}";
        let q = || query("a, b", "struct S;");
        assert_eq!(
            run(q(), &[parse_quote!(my_lib), parse_quote!(other)]),
            format!("{}[attrs(my_lib,other),]{}", head, tail)
        );
        // Nothing is added for a check that owns none.
        assert_eq!(run(q(), &[]), format!("{}[]{}", head, tail));
        // A raw identifier is its plain name, also when it comes first, and a repeated name is
        // kept once, in the order of first use.
        let plain_type = Ident::new("type", Span::call_site());
        let names = [
            parse_quote!(r#type),
            plain_type,
            parse_quote!(a),
            parse_quote!(r#a),
        ];
        assert_eq!(
            run(q(), &names),
            format!("{}[attrs(type,a),]{}", head, tail)
        );
        assert_eq!(ran.get(), 3);
    }

    #[test]
    fn an_error_in_the_answer_is_the_only_result() {
        // The answer of `Input::answer` is kept as is: a list that does not fit.
        let e = error_of(
            ts("@announce_format \"2\" [ a! ] S! => [] { struct S; } { [7u64; attr (a)] }"),
            &[],
        );
        assert!(
            e.contains("nomacrotocallafterthischeck") && !e.contains("finish!{"),
            "{}",
            e
        );
        // A call that is not the query: the list does not end with `finish!`, or has no entry.
        let e = error_of(ts("(expr) [ a!, b! ] S! => [] { struct S; }"), &[]);
        assert!(e.contains("isnottheattributequery"), "{}", e);
        let e = error_of(
            ts("[ a!, ::l::announce::__private::finish! ] { [7u64; attr (a)] }"),
            &[],
        );
        assert!(e.contains("exactlyoneentry"), "{}", e);
        // A reserved name, for the check that owns it: also with the raw identifier.
        for name in [parse_quote!(doc), parse_quote!(r#doc)] {
            let e = error_of(query("a", "struct S;"), &[parse_quote!(my_lib), name]);
            assert!(e.contains("`doc`cannotbeanownedattributename"), "{}", e);
        }
    }

    #[test]
    fn what_is_not_the_attribute_query_is_an_error_that_says_so() {
        // The call of an old check, `(ARGS), ITEM`, and anything else.
        for input in [
            "(), struct S;",
            "@announce_format \"2\" (x), struct S;",
            "not a check call",
            "",
        ] {
            let e = error_of(ts(input), &[]);
            assert!(
                e.contains("isnottheattributequerythat`#[announce]`sendstoitschecks")
                    && e.contains("cannotbecalledbyhand"),
                "{}: {}",
                input,
                e
            );
        }
        // Another version of the format has its own error.
        let e = error_of(
            ts("@announce_format \"1\" [ a!, ::l::announce::__private::finish! ] S! => [] { struct S; } { [7u64; attr (a)] }"),
            &[],
        );
        assert!(
            e.contains("incompatiblewireformat") && !e.contains("cannotbecalledbyhand"),
            "{}",
            e
        );
    }

    #[test]
    fn a_query_that_a_check_changed_gives_the_state_error() {
        let bad = |input: TokenStream| {
            let e = error_of(input, &[]);
            assert!(e.contains(STATE), "{}", e);
            e
        };
        // The list has the wrong head: the options ask for `b` after `a`, and the list has the
        // end of the chain after `a` already.
        let e = bad(by_hand("a!,", "", "struct S;", "a, b"));
        assert!(e.contains("notthecheckatthisplace"), "{}", e);
        // The right path at the wrong place: `c` is the first check, and the list has it at
        // the position of the second one.
        let e = bad(by_hand("c!, b!,", "", "struct S;", "c, a, b"));
        assert!(e.contains("notthecheckatthisplace"), "{}", e);
        // The list is longer than the checks: a check kept its head, or added a macro.
        let e = bad(by_hand("a!, a!, b!,", "", "struct S;", "a, b"));
        assert!(e.contains("moreelementsthanthechecks"), "{}", e);
        // The options have no check at all.
        let e = bad(by_hand("a!,", "", "struct S;", ""));
        assert!(e.contains("moreelementsthanthechecks"), "{}", e);
        // The place is what tells checks with one path apart: the first of two, here.
        let ok = checker(
            by_hand("c!, c!,", "", "struct S;", "c(1), c(2)"),
            &[],
            |c| {
                assert_eq!(s(&c.args), "1");
                Ok(TokenStream::new())
            },
        );
        assert!(!s(&ok).contains("compile_error"), "{}", s(&ok));
        // A path that differs in any token.
        bad(by_hand("a::c!,", "", "struct S;", "b::c"));
        bad(by_hand("c!,", "", "struct S;", "::c"));
        // REST is not the state of `#[announce]`.
        bad(ts("[ a!, ::l::announce::__private::finish! ] S! => [] { struct S; } { [7u64; weird (a)] }"));
        bad(ts("[ a!, ::l::announce::__private::finish! ] S! => [] { struct S; } { [7u64; attr (a)] extra }"));
        // And one that is not read at all: no group.
        let e = error_of(
            ts("[ a!, ::l::announce::__private::finish! ] S! => [] { struct S; } [7u64; attr (a)]"),
            &[],
        );
        assert!(e.contains("expectedcurlybraces"), "{}", e);
    }

    #[test]
    fn an_item_that_does_not_parse_is_left_to_the_derive() {
        // The closure is not called, and the query goes on: the derive of the trampoline
        // reports the syntax error, once.
        let out = s(checker(
            query("c", "pub struct S { pub a: }"),
            &[parse_quote!(my_lib)],
            |_| unreachable!("the item does not parse"),
        ));
        assert!(
            out.starts_with("::l::announce::__private::finish!{")
                && out.contains("attrs(my_lib),")
                && !out.contains("compile_error"),
            "{}",
            out
        );
    }
}
