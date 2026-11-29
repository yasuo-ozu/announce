//! Tools to write a *transformer*: a macro that rewrites a definition before the callback gets
//! it. This module is for the authors of transformers.
//!
//! `#[announce]` emits a *trampoline* next to an item. A call to a trampoline names a list of
//! macros. Each trampoline in the list adds an *entry*: the item with its `META`, the list of
//! extra data that the definer attached. The last macro of the list is the *callback*, which
//! gets all the entries. The caller puts a transformer in the list right after the definition it
//! rewrites:
//!
//! ```text
//! Partly! { [Partly!, my_lib::public_fields!, cb!] REST }
//! ```
//!
//! Here `public_fields!` is the transformer. It rewrites the newest [`Entry`], the one that
//! `Partly!` just added: the item, the `META`, or both. Then it forwards the call to `cb!`.
//! `REST` stands for the tokens that `cb!` gets unchanged. The definer writes a plain
//! `#[announce]`: the caller chooses the transformer.
//!
//! - [`transformer()`] runs a transformer. It is the body of a `#[proc_macro]` that rewrites the
//!   newest [`Entry`]. [`transformer_with_dummy()`] is the same for a transformer that reports
//!   its errors with `proc-macro-error`.
//! - [`signature_only()`] strips an item down to its signatures. Use it in a transformer that
//!   does what `announce::signature_only!` does.
//!
//! A transformer reports an error by returning `Err` from its closure: the result is then a
//! `compile_error!` alone, and the chain stops there. One that reports with `proc-macro-error`
//! (`abort!`, `emit_error!`) must call [`transformer_with_dummy()`] with
//! `proc_macro_error::set_dummy` instead: when it reports an error, `#[proc_macro_error]`
//! replaces the whole output of the macro with its errors and its dummy, so without a dummy the
//! callbacks after the transformer never run.

use crate::format::{Entry, Input};
use crate::tokens::contains_ident;
use proc_macro2::TokenStream;
use syn::{Error, Item, Result};
use template_quote::quote;

/// Runs a transformer: the body of a `#[proc_macro]` that gets the newest entry, rewrites it and
/// forwards to the next list element.
///
/// - `input` is the input of the proc macro: the tokens that the trampoline before it sends,
///   parsed as an [`Input`].
/// - `f` is the transformer itself. It gets the newest [`Entry`] by value and returns the
///   rewritten one, or a `syn::Error`.
///
/// The result forwards the input, with the newest entry replaced by the rewritten one, to the
/// next element of the list ([`Input::forward`]). A `syn::Error` (the input does not parse, it is
/// the attribute query that `#[announce]` sends to its checks ([`Input::is_attrs_query`]), there
/// is no entry, the transformer is the last element of the list, or `f` fails) becomes a
/// `compile_error!`, so the result can be returned from the proc macro as it is.
///
/// A transformer reports an error by returning `Err`, as above. One built on `proc-macro-error`
/// (`abort!`, `emit_error!`) must use [`transformer_with_dummy`] with
/// `proc_macro_error::set_dummy` instead: when it reports an error, proc-macro-error replaces
/// the whole output of the macro, so the chain stops and the callbacks after it never run.
///
/// ```
/// # use announce_core as announce;
/// # use proc_macro2 as proc_macro;
/// # use template_quote as quote;
/// /// Drops non-`pub` fields and lists the kept ones in META.
/// # const _: &str = stringify! {
/// #[proc_macro]
/// # };
/// pub fn public_fields(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
///     announce::transform::transformer(input.into(), |mut entry| {
///         // `entry` is an `announce::format::Entry`.
///         let mut item: syn::ItemStruct = syn::parse2(entry.item.clone())?;
///         if let syn::Fields::Named(fields) = &mut item.fields {
///             let all = std::mem::take(&mut fields.named);
///             fields.named = all
///                 .into_iter()
///                 .filter(|f| matches!(f.vis, syn::Visibility::Public(_)))
///                 .collect();
///             let kept = fields.named.iter().filter_map(|f| f.ident.as_ref());
///             entry.meta.push(syn::parse_quote!(fields(#(#kept),*)));
///         }
///         entry.item = quote::quote!(#item);
///         Ok(entry)
///     })
///     .into()
/// }
/// #
/// # let out = public_fields(syn::parse_quote! {
/// #     [t!, cb!] a::S! => [] { struct S { pub a: u8, b: u8, pub c: u8 } } REST
/// # });
/// # let out = out.to_string();
/// # assert!(out.starts_with("cb !"), "{}", out);
/// # assert!(out.contains("struct S { pub a : u8 , pub c : u8 }"), "{}", out);
/// # assert!(out.contains("fields (a , c)"), "{}", out);
/// ```
///
/// The function can be tested with `proc_macro2` streams, because it does not use the
/// `proc_macro` crate:
///
/// ```
/// # use announce_core as announce;
/// use announce::transform::transformer;
/// use proc_macro2::TokenStream;
///
/// let run = |input: TokenStream| {
///     transformer(input, |mut entry| {
///         entry.meta.push(syn::parse_quote!(seen));
///         Ok(entry)
///     })
///     .to_string()
/// };
/// // The next element gets the rewritten entry.
/// let out = run(syn::parse_quote! { [t!, cb!] a::S! => [] { struct S; } REST });
/// assert!(out.starts_with("cb !") && out.contains("[seen]"), "{}", out);
/// // Nothing to transform, and nothing to forward to.
/// assert!(run(syn::parse_quote! { [t!, cb!] REST }).contains("compile_error"));
/// assert!(run(syn::parse_quote! { [t!] a::S! => [] { struct S; } REST }).contains("compile_error"));
/// // The attribute query is for checks: a transformer that gets it reports an error.
/// let query = syn::parse_quote! { [t!, ::announce::__private::finish!] S! => [] { struct S; } };
/// assert!(run(query).contains("attribute query"));
/// ```
pub fn transformer(input: TokenStream, f: impl FnOnce(Entry) -> Result<Entry>) -> TokenStream {
    transform(input, None::<fn(TokenStream)>, f)
}

/// [`transformer`] for a transformer that reports its errors with `proc-macro-error`, or with
/// another crate that replaces the whole output of the macro when it reports an error. It takes
/// a hook, `dummy`, that sets the *dummy*: the tokens that such a crate emits, after its errors,
/// instead of what the macro returned.
///
/// # Why a dummy
///
/// `#[proc_macro_error]` catches an `abort!`, and when it holds any error (also one of an
/// `emit_error!`, which does not abort) the output of the macro is its errors followed by the
/// dummy, and **nothing that the function returned**. The output of a transformer is the call of
/// the next element of the list. Lost, the chain stops: the callbacks after the transformer never
/// run, and whatever they emit is missing, beside the error of the transformer.
///
/// So the dummy is the call of the next element, as if the transformer had not touched the
/// entry: the input forwarded ([`Input::forward`]) with the newest entry **untransformed**. The
/// callbacks then run on the entry as the definition gave it, and the error of the transformer is
/// the only error. announce does not depend on proc-macro-error: the setter is the argument
/// `dummy`.
///
/// # What it does
///
/// - `dummy` is called once with that forward, **before** `f` runs, so an `abort!` in `f` finds
///   it set. Its return value is ignored: `proc_macro_error::set_dummy` (it returns
///   `Option<TokenStream>`) can be passed as it is.
/// - It is called only when the forward exists: the input parses and is not the attribute query,
///   it has a newest entry, and the transformer is not the last element of the list. In the other
///   cases the result is a `compile_error!`, as for `transformer`, and `dummy` is not called
///   (`f` still runs when the transformer is the last element, as it does there).
/// - The rest is what [`transformer`] does, which writes no forward for a dummy.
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
/// /// Rejects a struct with generics, with `abort!`.
/// # const _: &str = stringify! {
/// #[proc_macro]
/// #[proc_macro_error::proc_macro_error]
/// # };
/// pub fn no_generics(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
///     announce::transform::transformer_with_dummy(
///         input.into(),
///         // The next element gets the entry as it was if `abort!` ends the transformer.
///         proc_macro_error::set_dummy,
///         |mut entry| {
///             let item: syn::ItemStruct = syn::parse2(entry.item.clone())?;
///             if !item.generics.params.is_empty() {
///                 proc_macro_error::abort!(item.generics, "generics are not supported");
///             }
///             entry.meta.push(syn::parse_quote!(no_generics));
///             Ok(entry)
///         },
///     )
///     .into()
/// }
/// #
/// # let run = |input: proc_macro2::TokenStream| {
/// #     proc_macro_error::entry(|| no_generics(input)).to_string()
/// # };
/// # let ok = run(syn::parse_quote! { [t!, cb!] a::S! => [] { struct S; } REST });
/// # assert!(ok.starts_with("cb !") && ok.contains("[no_generics]"), "{}", ok);
/// # // After the abort, the output is the call of `cb!` with the entry as it was.
/// # let aborted = run(syn::parse_quote! { [t!, cb!] a::S! => [] { struct S<T>(T); } REST });
/// # assert!(aborted.starts_with("cb !") && aborted.contains("struct S < T > (T) ;"), "{}", aborted);
/// # assert!(!aborted.contains("no_generics"), "{}", aborted);
/// ```
pub fn transformer_with_dummy<R>(
    input: TokenStream,
    dummy: impl FnOnce(TokenStream) -> R,
    f: impl FnOnce(Entry) -> Result<Entry>,
) -> TokenStream {
    transform(
        input,
        Some(|forward| {
            dummy(forward);
        }),
        f,
    )
}

/// [`transformer`] and [`transformer_with_dummy`]: without a hook, the forward for the dummy is
/// not written at all.
fn transform(
    input: TokenStream,
    dummy: Option<impl FnOnce(TokenStream)>,
    f: impl FnOnce(Entry) -> Result<Entry>,
) -> TokenStream {
    let run = || -> Result<TokenStream> {
        let mut input: Input = syn::parse2(input)?;
        input.refuse_query("transformer")?;
        // The newest entry is the first one.
        let newest = input.entries.first().cloned().ok_or_else(|| {
            Error::new(
                proc_macro2::Span::call_site(),
                "announce: a transformer must come after the definition it transforms",
            )
        })?;
        // The chain as it stands, with the newest entry as it came: set before `f` runs, so
        // that it is what the call to the next element is if `f` aborts.
        if let Some(dummy) = dummy {
            if let Some(forward) = input.forward() {
                dummy(forward);
            }
        }
        input.entries[0] = f(newest)?;
        input.forward().ok_or_else(|| {
            Error::new(
                proc_macro2::Span::call_site(),
                "announce: a transformer cannot be the last element of the continuation list",
            )
        })
    };
    run().unwrap_or_else(|e| e.to_compile_error())
}

/// Strips an item down to its signatures. This is what the [`signature_only!`] transformer does,
/// and custom transformers can use it too. That macro lists the rules: function bodies are
/// replaced with `{ ::core::unimplemented!() }`, except in a `const fn` and in a fn that
/// returns `impl Trait`.
///
/// [`signature_only!`]: https://docs.rs/announce/latest/announce/macro.signature_only.html
pub fn signature_only(item: &mut Item) {
    fn returns_impl(sig: &syn::Signature) -> bool {
        match &sig.output {
            syn::ReturnType::Default => false,
            syn::ReturnType::Type(_, ty) => contains_ident(quote!(#ty), "impl"),
        }
    }
    fn placeholder() -> syn::Block {
        syn::parse_quote!({ ::core::unimplemented!() })
    }
    match item {
        Item::Trait(t) => {
            for ti in &mut t.items {
                if let syn::TraitItem::Fn(f) = ti {
                    if f.default.is_some() && !returns_impl(&f.sig) {
                        f.default = Some(placeholder());
                    }
                }
            }
        }
        Item::Impl(i) => {
            for ii in &mut i.items {
                if let syn::ImplItem::Fn(f) = ii {
                    if !returns_impl(&f.sig) && f.sig.constness.is_none() {
                        f.block = placeholder();
                    }
                }
            }
        }
        Item::Fn(f) => {
            // `const fn` bodies are kept: a re-emitted `const` may call them.
            if !returns_impl(&f.sig) && f.sig.constness.is_none() {
                *f.block = placeholder();
            }
        }
        Item::Mod(m) => {
            if let Some((_, items)) = &mut m.content {
                for i in items {
                    signature_only(i);
                }
            }
        }
        _ => {}
    }
}

/// The entry point of the hidden macro `signature_only!`, in a module of its own: it is reachable
/// at the crate root only, not as `transform::..`, which `announce::transform` re-exports.
pub(crate) mod macro_entry {
    use super::{signature_only, transformer};
    use proc_macro2::TokenStream;
    use syn::Item;

    /// The body of `announce::signature_only!`, the transformer that strips the newest entry
    /// down to its signatures ([`signature_only()`](super::signature_only)). Not part of the
    /// API: the `#[proc_macro]` of `announce-macros` calls it.
    #[doc(hidden)]
    pub fn signature_only_macro(input: TokenStream) -> TokenStream {
        transformer(input, |mut entry| {
            let mut item: Item = syn::parse2(entry.item.clone())?;
            signature_only(&mut item);
            entry.item = template_quote::ToTokens::to_token_stream(&item);
            Ok(entry)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn squash(ts: impl template_quote::ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    #[test]
    fn transformer_replaces_only_the_newest_entry_and_needs_a_next_element() {
        let run = |input: TokenStream| {
            squash(transformer(input, |mut entry| {
                entry.meta.push(syn::parse_quote!(seen));
                Ok(entry)
            }))
        };
        let out = run(syn::parse_quote! {
            [t!, cb!] b::T! => [] { struct T; } a::S! => [] { struct S; } REST
        });
        assert!(out.starts_with("cb!{"), "{}", out);
        assert!(out.contains("b::T!=>[seen]{structT;}"), "{}", out);
        assert!(out.contains("a::S!=>[]{structS;}"), "{}", out);
        assert!(out.ends_with("REST}"), "{}", out);
        let err = run(syn::parse_quote! { [t!, cb!] REST });
        assert!(err.contains("mustcomeafter"), "{}", err);
        let err = run(syn::parse_quote! { [t!] a::S! => [] { struct S; } REST });
        assert!(err.contains("cannotbethelast"), "{}", err);
    }

    type Log = std::cell::RefCell<Vec<String>>;

    /// `transformer_with_dummy` with a hook that logs `dummy: TOKENS` and a transformer that
    /// logs `transform` and tags the entry. The result is the tokens, as printed.
    fn run_logged(input: TokenStream, log: &Log) -> String {
        squash(transformer_with_dummy(
            input,
            |dummy| log.borrow_mut().push(format!("dummy: {}", squash(dummy))),
            |mut entry| {
                log.borrow_mut().push("transform".to_string());
                entry.meta.push(syn::parse_quote!(seen));
                Ok(entry)
            },
        ))
    }

    #[test]
    fn the_dummy_is_the_forward_of_the_unchanged_input_set_once_before_the_transformer() {
        let input = || -> TokenStream {
            syn::parse_quote! {
                [t!, cb!, last!] b::T! => [x] { struct T; } a::S! => [] { struct S; } REST
            }
        };
        let log = Log::default();
        let out = run_logged(input(), &log);
        // What the next element gets if the transformer does not change anything.
        let forward = squash(syn::parse2::<Input>(input()).unwrap().forward().unwrap());
        assert!(forward.starts_with("cb!{") && forward.contains("b::T!=>[x]{structT;}"));
        // Once, before the transformer, with exactly that.
        assert_eq!(
            *log.borrow(),
            [format!("dummy: {}", forward), "transform".into()]
        );
        // The output has the rewritten entry, so it is not the dummy.
        assert!(out.contains("b::T!=>[x,seen]{structT;}"), "{}", out);
        assert_ne!(out, forward);
    }

    #[test]
    fn the_dummy_is_what_the_output_is_when_the_transformer_changes_nothing() {
        let input = || -> TokenStream {
            syn::parse_quote! { [t!, cb!] a::S! => [] { struct S; } REST }
        };
        let dummy = Log::default();
        let out = squash(transformer_with_dummy(
            input(),
            |d| dummy.borrow_mut().push(squash(d)),
            Ok,
        ));
        assert_eq!(*dummy.borrow(), [out]);
    }

    #[test]
    fn the_dummy_is_set_when_the_transformer_fails() {
        let log = Log::default();
        let out = squash(transformer_with_dummy(
            syn::parse_quote! { [t!, cb!] a::S! => [] { struct S; } REST },
            |dummy| log.borrow_mut().push(squash(dummy)),
            |_| Err(Error::new(proc_macro2::Span::call_site(), "no good")),
        ));
        // The error is the result, as with `transformer`, and the dummy was set before it.
        assert!(
            out.starts_with("::core::compile_error!") && out.contains("nogood"),
            "{}",
            out
        );
        assert_eq!(log.borrow().len(), 1);
        assert!(
            log.borrow()[0].starts_with("cb!{") && log.borrow()[0].contains("a::S!=>[]{structS;}")
        );
    }

    #[test]
    fn the_dummy_is_not_set_when_there_is_no_forward() {
        let never = |_: TokenStream| unreachable!("the dummy must not be set");
        let attrs_query: TokenStream =
            syn::parse_quote! { [t!, ::announce::__private::finish!] S! => [] { struct S; } };
        let cases: Vec<(&str, TokenStream, &str)> = vec![
            // No newest entry.
            (
                "no entry",
                syn::parse_quote! { [t!, cb!] REST },
                "mustcomeafter",
            ),
            // No next element: the transformer is the last one.
            (
                "last element",
                syn::parse_quote! { [t!] a::S! => [] { struct S; } REST },
                "cannotbethelast",
            ),
            // The attribute query is for checks.
            ("attribute query", attrs_query, "attributequery"),
        ];
        for (what, input, wanted) in cases {
            let plain = squash(transformer(input.clone(), Ok));
            let out = squash(transformer_with_dummy(input, never, Ok));
            assert_eq!(out, plain, "{}", what);
            assert!(
                out.starts_with("::core::compile_error!"),
                "{}: {}",
                what,
                out
            );
            assert!(out.contains(wanted), "{}: {}", what, out);
        }
        // Not an input at all.
        let out = squash(transformer_with_dummy(TokenStream::new(), never, |_| {
            unreachable!("no input")
        }));
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        // With no next element `f` still runs, as it does for `transformer`, and its error
        // is the result.
        let ran = std::cell::Cell::new(false);
        let out = squash(transformer_with_dummy(
            syn::parse_quote! { [t!] a::S! => [] { struct S; } REST },
            never,
            |_| {
                ran.set(true);
                Err(Error::new(proc_macro2::Span::call_site(), "no good"))
            },
        ));
        assert!(ran.get() && out.contains("nogood"), "{}", out);
    }

    #[test]
    fn transformer_is_transformer_with_a_hook_that_does_nothing() {
        let input = || -> TokenStream {
            syn::parse_quote! { [t!, cb!] b::T! => [x] { struct T; } a::S! => [] { struct S; } REST }
        };
        let tag = |mut entry: Entry| {
            entry.meta.push(syn::parse_quote!(seen));
            Ok(entry)
        };
        let fail = |_: Entry| Err(Error::new(proc_macro2::Span::call_site(), "no good"));
        assert_eq!(
            squash(transformer(input(), tag)),
            squash(transformer_with_dummy(input(), |_| (), tag))
        );
        assert_eq!(
            squash(transformer(input(), tag)),
            "cb!{@announce_format\"2\"[cb!]b::T!=>[x,seen]{structT;}a::S!=>[]{structS;}REST}"
        );
        assert_eq!(
            squash(transformer(input(), fail)),
            squash(transformer_with_dummy(input(), |_| (), fail))
        );
    }
}
