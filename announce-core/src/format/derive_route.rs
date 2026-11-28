//! The derive and attribute route: the payload of the dummy enum, and [`redirect`].

use crate::format::{format_prefix, split_format};
use proc_macro2::TokenStream;
use syn::Path;
use template_quote::quote;

/// Extracts the trampoline payload from the dummy enum that a derive or
/// attribute continuation receives. Spans, hygiene and `$crate` survive.
pub(crate) fn payload(item: TokenStream) -> Option<TokenStream> {
    let di: syn::DeriveInput = syn::parse2(item).ok()?;
    let e = match di.data {
        syn::Data::Enum(e) => e,
        _ => return None,
    };
    let v = e.variants.first()?;
    if v.ident != "__AnnouncePayload" || e.variants.len() != 1 {
        return None;
    }
    let f = match &v.discriminant.as_ref()?.1 {
        syn::Expr::Field(f) => f,
        _ => return None,
    };
    let t = match &*f.base {
        syn::Expr::Tuple(t) => t,
        _ => return None,
    };
    let m = match t.elems.first()? {
        syn::Expr::Macro(m) => m,
        _ => return None,
    };
    if !m.mac.path.is_ident("stringify") {
        return None;
    }
    Some(m.mac.tokens.clone())
}

/// For a derive or attribute whose name clashes with a trampoline: if `item` is a
/// trampoline dummy, returns `target! { @announce_format "2" @__announce_self {
/// target } @__announce_dollar { $ } payload }`. Otherwise returns `None`.
///
/// `target` is the absolute path of the `#[announce(macro_name = ..)]` macro. Pick
/// a path that is valid at the user's site. The prefixes are for the trampoline (see
/// [the wire format](crate::format)). `@announce_format "2"` is the version of
/// the format; the payload of the dummy starts with it, and it is moved to the front
/// of the call. The trampoline needs its own path to call itself again, when it holds
/// a large item once, and a real `$` to un-escape an item or a META that has `$` in it.
///
/// In a proc-macro crate this is a `#[proc_macro_derive(Parse)]` function. The example is run
/// as a doctest, which cannot define a proc macro: it has no attribute, and `proc_macro`
/// stands for `proc_macro2`.
///
/// ```
/// # use announce_core as announce;
/// # use announce::format::{Cont, ContList};
/// # use proc_macro2 as proc_macro;
/// # use proc_macro::TokenStream;
/// pub fn derive_parse(input: TokenStream) -> TokenStream {
///     if let Some(out) = announce::format::redirect(input.clone().into(), &syn::parse_quote!(::pars::ParseAnnounce)) {
///         return out.into();
///     }
///     // normal derive
/// #   TokenStream::new()
/// }
/// #
/// # // The dummy of a trampoline call goes to `::pars::ParseAnnounce!`, other items do not.
/// # let dummy = ContList(vec![Cont::derive(syn::parse_quote!(Parse))]).invoke(TokenStream::new());
/// # let out = derive_parse(dummy).to_string();
/// # assert!(out.starts_with(":: pars :: ParseAnnounce !"), "{}", out);
/// # assert!(derive_parse(syn::parse_quote! { struct S; }).is_empty());
/// ```
pub fn redirect(item: TokenStream, target: &Path) -> Option<TokenStream> {
    // The payload starts with `@announce_format "VERSION"`, written by whoever
    // made the dummy. A call starts with it, before the two prefixes below, and
    // keeps the version it was made with, so that a trampoline of another version
    // reports the mismatch. A payload without it (a hand-made dummy) gets the
    // version of this crate.
    let (format, body) = split_format(payload(item)?);
    let format = format.unwrap_or_else(format_prefix);
    // A trampoline whose payload or META contains `$` needs a real `$` from its
    // caller (`@__announce_dollar { $ }`); the others ignore it. A trampoline
    // that holds its item once calls itself again and needs its own path
    // (`@__announce_self { path }`); the others ignore that too. The derive route cannot re-invoke the
    // trampoline itself, so both prefixes are always added here.
    let dollar = proc_macro2::Punct::new('$', proc_macro2::Spacing::Alone);
    Some(quote! {
        #target ! { #format @__announce_self { #target } @__announce_dollar { #dollar } #body }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{Cont, ContList, Input};
    use crate::test_util::s;

    #[test]
    fn redirect_ignores_ordinary_items() {
        let target: Path = syn::parse_quote!(::x::Y);
        for item in [
            template_quote::quote! { struct S; },
            template_quote::quote! { enum E { A, B } },
            template_quote::quote! { enum E { __AnnouncePayload } },
            template_quote::quote! { enum E { __AnnouncePayload = 1 } },
            template_quote::quote! { enum E { __AnnouncePayload = (1, 0).1 } },
            template_quote::quote! { enum E { __AnnouncePayload = (other!{ x }, 0).1 } },
            template_quote::quote! { enum E { __AnnouncePayload = (stringify!{ x }, 0).1, B } },
            template_quote::quote! { enum E { Other = (stringify!{ x }, 0).1 } },
            template_quote::quote! { fn f() {} },
        ] {
            assert!(payload(item.clone()).is_none(), "{}", item);
            assert!(redirect(item.clone(), &target).is_none(), "{}", item);
        }
    }

    #[test]
    fn redirect_wraps_the_payload_with_the_dollar_prefix() {
        let list: ContList = [
            Cont::derive(syn::parse_quote!(p::D)),
            Cont::bang(syn::parse_quote!(cb)),
        ]
        .into_iter()
        .collect();
        let dummy = list.invoke(template_quote::quote!(body));
        let out = redirect(dummy.clone(), &syn::parse_quote!(::x::Y)).unwrap();
        let out_s = s(&out);
        assert!(
            out_s.starts_with(
                "::x::Y!{@announce_format\"2\"@__announce_self{::x::Y}@__announce_dollar{$}[#[derive(p::D)]__AnnounceT_"
            ),
            "{}",
            out_s
        );
        assert!(out_s.ends_with("cb!]body}"), "{}", out_s);
        // The prefix of the payload is moved to the front, not copied.
        assert_eq!(out_s.matches("@announce_format").count(), 1, "{}", out_s);
        // The `$` is a real punct, not a string.
        let has_dollar = out.into_iter().any(|tt| match tt {
            proc_macro2::TokenTree::Group(g) => g
                .stream()
                .into_iter()
                .any(|t| matches!(t, proc_macro2::TokenTree::Group(g2) if g2.stream().into_iter().any(|x| matches!(x, proc_macro2::TokenTree::Punct(p) if p.as_char() == '$')))),
            _ => false,
        });
        assert!(has_dollar);
        // What `redirect` produces parses as an `Input` (the prefix is skipped).
        let input: Input = syn::parse2(
            match redirect(dummy, &syn::parse_quote!(::x::Y))
                .unwrap()
                .into_iter()
                .last()
            {
                Some(proc_macro2::TokenTree::Group(g)) => g.stream(),
                other => panic!("{:?}", other),
            },
        )
        .unwrap();
        assert_eq!(input.list.0.len(), 2);
        assert_eq!(s(input.rest), "body");
    }
}
