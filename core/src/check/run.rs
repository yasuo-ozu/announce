//! Running a check: [`checker`] and [`checker_with_dummy`], and what they give to the check,
//! [`CheckInput`].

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
/// A check reports an error by returning `Err`. A check built on `proc-macro-error` (`abort!`,
/// `emit_error!`) must use [`checker_with_dummy`] with `proc_macro_error::set_dummy` instead:
/// when it reports an error, proc-macro-error replaces the whole output of the macro, so the
/// answer to the query is lost, and with it the item and its trampoline.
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
    checker_with_dummy(input, attributes, |_| (), f)
}

/// [`checker`] for a check that reports its errors with `proc-macro-error`, or with another
/// crate that replaces the whole output of the macro when it reports an error. It takes a hook,
/// `dummy`, that sets the *dummy*: the tokens that such a crate emits, after its errors, instead
/// of what the macro returned.
///
/// # Why a dummy
///
/// `#[proc_macro_error]` catches an `abort!`, and when it holds any error (also one of an
/// `emit_error!`, which does not abort) the output of the macro is its errors followed by the
/// dummy, and **nothing that the function returned**. The output of a check is the tokens of `f`
/// followed by the answer to the query ([`Input::answer`](crate::format::Input::answer)), and the
/// answer is what makes the chain go on to the item and its trampoline. Lost, the item and its
/// trampoline are not emitted, and every use of the item fails with "cannot find macro", beside
/// the error of the check.
///
/// So the answer must be the dummy: the output is then the errors of the check and the answer,
/// as it is when `f` returns an `Err`. announce does not depend on proc-macro-error: the setter
/// is the argument `dummy`.
///
/// # What it does
///
/// - `dummy` is called once with the answer, exactly the tokens that the result ends with, and
///   **before** `f` runs, so an `abort!` in `f` finds it set. Its return value is ignored:
///   `proc_macro_error::set_dummy` (it returns `Option<TokenStream>`) can be passed as it is.
/// - It is called when `f` runs, and only then: the input is the query, the answer can be made,
///   and the item parses. When `checker` would return a `compile_error!` without running `f`
///   (see there), the result is the same and `dummy` is not called. (A dummy for an item that
///   `syn` cannot parse would never be used: `f` does not run, and the derive of the
///   trampoline reports the syntax error.)
/// - The rest is [`checker`], which calls this function with a hook that does nothing.
///
/// ```
/// # use announce_core as announce;
/// # use proc_macro2 as proc_macro;
/// # // A stand-in for the crate `proc_macro_error`, so that this doctest does not depend on it:
/// # // `abort!` unwinds, `set_dummy` keeps the dummy, and `entry` is what the attribute
/// # // `#[proc_macro_error]` does around the body: the output is the dummy after an abort.
/// # mod proc_macro_error {
/// #     use proc_macro2::TokenStream;
/// #     use std::cell::RefCell;
/// #     thread_local!(static DUMMY: RefCell<Option<TokenStream>> = RefCell::new(None));
/// #     pub fn set_dummy(dummy: TokenStream) -> Option<TokenStream> {
/// #         DUMMY.with(|d| d.replace(Some(dummy)))
/// #     }
/// #     macro_rules! abort {
/// #         ($span:expr, $msg:expr) => {{
/// #             let _ = &$span;
/// #             std::panic::resume_unwind(Box::new($msg))
/// #         }};
/// #     }
/// #     pub(crate) use abort;
/// #     pub fn entry(body: impl FnOnce() -> TokenStream) -> TokenStream {
/// #         let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
/// #         let dummy = DUMMY.with(|d| d.borrow_mut().take());
/// #         out.unwrap_or_else(|_| dummy.unwrap_or_default())
/// #     }
/// # }
/// /// Rejects `#[my_lib(bad)]` with `abort!`.
/// # const _: &str = stringify! {
/// #[proc_macro]
/// #[proc_macro_error::proc_macro_error]
/// # };
/// pub fn my_check(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
///     announce::check::checker_with_dummy(
///         input.into(),
///         &[syn::parse_quote!(my_lib)],
///         // The answer to the query is what `#[proc_macro_error]` emits after the error.
///         proc_macro_error::set_dummy,
///         |c| {
///             for attr in c.owned_attributes() {
///                 if attr.parse_args::<syn::Ident>().map_or(false, |i| i == "bad") {
///                     proc_macro_error::abort!(attr, "`bad` is not allowed");
///                 }
///             }
///             Ok(proc_macro2::TokenStream::new())
///         },
///     )
///     .into()
/// }
/// #
/// # let query = |item: &str| {
/// #     let call = announce::announce("my_check".parse().unwrap(), item.parse().unwrap());
/// #     syn::parse2::<syn::Macro>(call).unwrap().tokens
/// # };
/// # let run = |item: &str| {
/// #     proc_macro_error::entry(|| my_check(query(item))).to_string()
/// # };
/// # let ok = run("struct S { #[my_lib(skip)] a: u8 }");
/// # assert!(ok.starts_with(":: announce :: __private :: finish !"), "{}", ok);
/// # // After the abort, the output is the answer: the query goes on to the item.
/// # let aborted = run("struct S { #[my_lib(bad)] a: u8 }");
/// # assert!(aborted.starts_with(":: announce :: __private :: finish !"), "{}", aborted);
/// # assert!(aborted.contains("bad"), "{}", aborted);
/// ```
pub fn checker_with_dummy<R>(
    input: TokenStream,
    attributes: &[Ident],
    dummy: impl FnOnce(TokenStream) -> R,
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
            // What the output ends with, set before `f` runs: if `f` aborts, it is all that the
            // check emits besides its errors.
            dummy(answer.clone());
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
    use proc_macro2::TokenTree;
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
    /// `#[announce]` writes. The path of `announce` is `::l::announce`.
    fn query(attr: &str, item: &str) -> TokenStream {
        input_of(crate::announce(
            ts(&format!("announce = ::l::announce, {}", attr)),
            ts(item),
        ))
    }

    /// A query written by hand: the `list` (with the `finish!` of `::l::announce`, which is
    /// added), the `META` of the entry, and the options in REST.
    fn by_hand(list: &str, meta: &str, item: &str, options: &str) -> TokenStream {
        ts(&format!(
            "@announce_format \"2\" [ {} ::l::announce::__private::finish! ] S! => [ {} ] {{ {} }} \
             {{ announce = ::l::announce, {} }}",
            list, meta, item, options
        ))
    }

    /// The error that `checker` returns for `input`, with the closure that must not run.
    fn error_of(input: TokenStream) -> String {
        let out = s(checker(input, &[], |_| {
            unreachable!("the check must not run")
        }));
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        out
    }

    const STATE: &str = "waschangedbyacheck";

    #[test]
    fn each_check_runs_once_with_its_own_args_and_the_query_goes_on() {
        let seen = std::cell::RefCell::new(Vec::new());
        let run = |input: TokenStream| {
            checker(input, &[parse_quote!(my_lib)], |c| {
                seen.borrow_mut().push(s(&c.args));
                Ok(quote! { pub const RAN: u8 = 1; })
            })
        };
        // Two checks with one path and different arguments, one with another path, and a bare
        // path (no arguments). Each call runs one check, and has the call of the next one.
        let mut out = run(query("c(1), c(2), d::c(1, x), e", "struct S;"));
        assert!(
            s(&out).starts_with("pubconstRAN:u8=1;c!{@announce_format\"2\"[c!,d::c!,e!,::l::announce::__private::finish!]S!=>[attrs(my_lib),]{structS;}"),
            "{}",
            s(&out)
        );
        for _ in 0..3 {
            out = run(input_of(out));
        }
        assert!(
            s(&out).contains("::l::announce::__private::finish!{@announce_format\"2\"[::l::announce::__private::finish!]S!=>[attrs(my_lib),attrs(my_lib),attrs(my_lib),attrs(my_lib),]"),
            "{}",
            s(&out)
        );
        assert_eq!(*seen.borrow(), ["1", "2", "1,x", ""]);
    }

    #[test]
    fn a_call_that_checker_cannot_run_is_the_only_result() {
        let finish = "::l::announce::__private::finish!";
        let table = [
            // The answer cannot be made (the list ends with this check): no call of a next
            // macro goes with the error.
            (
                ts("@announce_format \"2\" [ a! ] S! => [] { struct S; } { a }"),
                vec!["nomacrotocallafterthischeck"],
                vec!["finish!{"],
            ),
            // Not the query: the call of an earlier version of announce, `(ARGS), ITEM`, and
            // nothing.
            (
                ts("@announce_format \"2\" (x), struct S;"),
                vec![
                    "isnottheattributequerythat`#[announce]`sendstoitschecks",
                    "cannotbecalledbyhand",
                ],
                vec![],
            ),
            (
                TokenStream::new(),
                vec![
                    "isnottheattributequerythat`#[announce]`sendstoitschecks",
                    "cannotbecalledbyhand",
                ],
                vec![],
            ),
            // Another version of the format has its own error.
            (
                ts(&format!(
                    "@announce_format \"1\" [ a!, {} ] S! => [] {{ struct S; }} {{ a }}",
                    finish
                )),
                vec!["incompatiblewireformat"],
                vec!["cannotbecalledbyhand"],
            ),
            // A query that a check changed: the list is longer than the checks of `#[announce]`,
            // its head is not the check at its place (any token of the path tells), or REST is
            // not the state that `#[announce]` wrote.
            (
                by_hand("a!, a!, b!,", "", "struct S;", "a, b"),
                vec![STATE, "moreelementsthanthechecks"],
                vec![],
            ),
            (
                by_hand("a::c!,", "", "struct S;", "b::c"),
                vec![STATE, "notthecheckatthisplace"],
                vec![],
            ),
            (
                by_hand("c!,", "", "struct S;", "::c"),
                vec![STATE, "notthecheckatthisplace"],
                vec![],
            ),
            (
                ts(&format!(
                    "[ a!, {} ] S! => [] {{ struct S; }} {{ a }} extra",
                    finish
                )),
                vec![STATE],
                vec![],
            ),
        ];
        for (input, wanted, unwanted) in table {
            let e = error_of(input);
            for text in wanted {
                assert!(e.contains(text), "{}: {}", text, e);
            }
            for text in unwanted {
                assert!(!e.contains(text), "{}: {}", text, e);
            }
        }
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

    /// The log of a run: what the hook got and when, and when the check ran.
    type Log = std::cell::RefCell<Vec<String>>;

    /// `checker_with_dummy` for `input` with a hook that logs `dummy: TOKENS` and a check that
    /// logs `check` and returns `RAN`. The result is the tokens, as printed.
    fn run_logged(input: TokenStream, names: &[Ident], log: &Log) -> String {
        s(checker_with_dummy(
            input,
            names,
            |dummy| log.borrow_mut().push(format!("dummy: {}", s(dummy))),
            |_| {
                log.borrow_mut().push("check".to_string());
                Ok(quote! { pub const RAN: u8 = 1; })
            },
        ))
    }

    #[test]
    fn the_dummy_is_the_forwarded_query_set_once_before_the_check() {
        let names: [Ident; 1] = [parse_quote!(my_lib)];
        let log = Log::default();
        let out = run_logged(query("c(1), d", "struct S;"), &names, &log);
        // The query that the normal output ends with: what `Input::answer` gives.
        let answer = s(syn::parse2::<Input>(query("c(1), d", "struct S;"))
            .unwrap()
            .answer(&names));
        assert!(answer.starts_with("d!{@announce_format\"2\""), "{}", answer);
        // Once, before the check, with exactly that.
        assert_eq!(
            *log.borrow(),
            [format!("dummy: {}", answer), "check".into()]
        );
        // The output is what the check returned, then the dummy.
        assert_eq!(out, format!("pubconstRAN:u8=1;{}", answer));
    }

    #[test]
    fn the_dummy_is_what_the_output_ends_with_when_the_check_fails() {
        let log = Log::default();
        let out = s(checker_with_dummy(
            query("c", "struct S;"),
            &[],
            |dummy| log.borrow_mut().push(s(dummy)),
            |_| Err(syn::Error::new(proc_macro2::Span::call_site(), "no good")),
        ));
        let dummy = log.borrow()[0].clone();
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        assert!(out.contains("nogood") && out.ends_with(&dummy), "{}", out);
        assert!(
            dummy.starts_with("::l::announce::__private::finish!{"),
            "{}",
            dummy
        );
        assert_eq!(log.borrow().len(), 1);
    }

    #[test]
    fn the_dummy_is_not_set_when_the_check_does_not_run() {
        let never = |_: TokenStream| unreachable!("the dummy must not be set");
        let names: [Ident; 1] = [parse_quote!(my_lib)];
        let finish = "::l::announce::__private::finish!";
        let reserved: [Ident; 1] = [parse_quote!(doc)];
        let cases: Vec<(&str, TokenStream, &[Ident], &str)> = vec![
            // Not the query: the call of an earlier version of announce, and nothing.
            (
                "not the query",
                ts("@announce_format \"2\" (x), struct S;"),
                &names,
                "cannotbecalledbyhand",
            ),
            ("empty", TokenStream::new(), &names, "cannotbecalledbyhand"),
            // The answer fails: a reserved name.
            (
                "reserved name",
                query("c", "struct S;"),
                &reserved,
                "`doc`cannotbeanownedattributename",
            ),
            // The answer fails: no macro to call after this check.
            (
                "last element",
                ts("@announce_format \"2\" [ a! ] S! => [] { struct S; } { a }"),
                &names,
                "nomacrotocallafterthischeck",
            ),
            // The options were changed by a check.
            (
                "changed options",
                by_hand("a!, b!,", "", "struct S;", "a, b, c"),
                &names,
                STATE,
            ),
            (
                "another check",
                ts(&format!(
                    "@announce_format \"2\" [ a!, {} ] S! => [] {{ struct S; }} {{ b }}",
                    finish
                )),
                &names,
                STATE,
            ),
        ];
        for (what, input, attributes, wanted) in cases {
            let plain = s(checker(input.clone(), attributes, |_| {
                unreachable!("no check")
            }));
            let out = s(checker_with_dummy(input, attributes, never, |_| {
                unreachable!("the check must not run")
            }));
            // The same compile_error! as `checker`, and no more.
            assert_eq!(out, plain, "{}", what);
            assert!(
                out.starts_with("::core::compile_error!"),
                "{}: {}",
                what,
                out
            );
            assert!(out.contains(wanted), "{}: {}", what, out);
        }
    }

    #[test]
    fn the_dummy_is_not_set_for_an_item_that_does_not_parse() {
        // `f` does not run for it (the derive of the trampoline reports the syntax error), so
        // nothing could abort, and no dummy is set. The query goes on as with `checker`.
        let input = query("c", "pub struct S { pub a: }");
        let out = s(checker_with_dummy(
            input.clone(),
            &[],
            |_| unreachable!("the dummy must not be set"),
            |_| unreachable!("the item does not parse"),
        ));
        assert_eq!(
            out,
            s(checker(input, &[], |_| unreachable!(
                "the item does not parse"
            )))
        );
        assert!(
            out.starts_with("::l::announce::__private::finish!{"),
            "{}",
            out
        );
    }

    #[test]
    fn checker_is_checker_with_a_hook_that_does_nothing() {
        let names: [Ident; 1] = [parse_quote!(my_lib)];
        let input = || query("c(1), d::e(2)", "struct S { #[my_lib(a)] x: u8 }");
        let ok = |_: &mut CheckInput| Ok(quote! { pub const RAN: u8 = 1; });
        let err = |c: &mut CheckInput| -> Result<TokenStream> {
            Err(syn::Error::new_spanned(&c.item, format!("bad {}", c.args)))
        };
        let (a, b) = (
            s(checker(input(), &names, ok)),
            s(checker_with_dummy(input(), &names, |_| (), ok)),
        );
        assert_eq!(a, b);
        assert!(
            a.starts_with("pubconstRAN:u8=1;d::e!{@announce_format\"2\""),
            "{}",
            a
        );
        let (a, b) = (
            s(checker(input(), &names, err)),
            s(checker_with_dummy(input(), &names, |_| (), err)),
        );
        assert_eq!(a, b);
        assert!(
            a.starts_with("::core::compile_error!") && a.contains("bad1"),
            "{}",
            a
        );
        assert!(
            a.contains("d::e!{@announce_format\"2\"") && !a.contains("RAN"),
            "{}",
            a
        );
    }
}
