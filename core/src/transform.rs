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
//!   newest [`Entry`].
//! - [`signature_only()`] strips an item down to its signatures. Use it in a transformer that
//!   does what `announce::signature_only!` does.

use crate::format::{Entry, Input};
use crate::tokens::contains_ident;
use proc_macro2::TokenStream;
use syn::{Error, Item, Result};
use template_quote::quote;

impl Input {
    /// The newest entry, the one a transformer rewrites.
    pub(crate) fn newest(&self) -> Option<&Entry> {
        self.entries.first()
    }

    /// For a transformer: forwards to the next element with the newest entry replaced by
    /// `entry`. Errors if there is no entry or no next element.
    pub(crate) fn forward_transformed(&self, entry: Entry) -> Result<TokenStream> {
        if self.entries.is_empty() {
            return Err(Error::new(
                proc_macro2::Span::call_site(),
                "announce: a transformer must come after the definition it transforms, \
                 e.g. `[F!, transformer!, callback!]`",
            ));
        }
        let mut next = self.clone();
        next.entries[0] = entry;
        next.forward().ok_or_else(|| {
            Error::new(
                proc_macro2::Span::call_site(),
                "announce: a transformer cannot be the last element of the continuation list",
            )
        })
    }
}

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
    let run = || -> Result<TokenStream> {
        let input: Input = syn::parse2(input)?;
        input.refuse_query("transformer")?;
        let newest = input.newest().cloned().ok_or_else(|| {
            Error::new(
                proc_macro2::Span::call_site(),
                "announce: a transformer must come after the definition it transforms",
            )
        })?;
        input.forward_transformed(f(newest)?)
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
    fn newest_is_the_first_entry_and_forward_transformed_replaces_it() {
        let input: Input = syn::parse_quote! {
            [t!, cb!] b::T! => [] { struct T; } a::S! => [] { struct S; } REST
        };
        assert_eq!(squash(&input.newest().unwrap().item), "structT;");
        let mut entry = input.newest().unwrap().clone();
        entry.meta.push(syn::parse_quote!(seen));
        let out = squash(input.forward_transformed(entry).unwrap());
        assert!(out.starts_with("cb!{"), "{}", out);
        assert!(out.contains("b::T!=>[seen]{structT;}"), "{}", out);
        assert!(out.contains("a::S!=>[]{structS;}"), "{}", out);
        assert!(out.ends_with("REST}"), "{}", out);
    }

    #[test]
    fn forward_transformed_needs_an_entry_and_a_next_element() {
        let last: Input = syn::parse_quote! { [t!] a::S! => [] { struct S; } REST };
        let entry = last.newest().unwrap().clone();
        let no_entry: Input = syn::parse_quote! { [t!, cb!] REST };
        assert!(no_entry.newest().is_none());
        let err = no_entry.forward_transformed(entry.clone()).unwrap_err();
        assert!(err.to_string().contains("must come after"), "{}", err);
        let err = last.forward_transformed(entry).unwrap_err();
        assert!(err.to_string().contains("cannot be the last"), "{}", err);
    }
}
