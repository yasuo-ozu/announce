//! An entry of a chain, [`Entry`], and the elements of its `META`, [`Meta`].

use crate::format::owned::owned_from_metas;
use crate::format::{Cont, OwnedAttrs, TypeLeak};
use proc_macro2::TokenStream;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Path, Result, Token};
use template_quote::{quote, ToTokens};

/// One `META` element: `path` or `path(args)`.
///
/// It is also one check or `meta = ..` entry of `#[announce(..)]` before it is listed
/// (`announce::machinery::Check` is this type). As a check
/// (`#[announce(my_lib::check(args))]`) it runs at the definition, as
/// `path! { @announce_format "1" (args), ITEM }`. As a `meta` entry it is only listed in `META`.
#[derive(Clone, Debug)]
pub struct Meta {
    /// `path` of `path(args)`.
    pub path: Path,
    /// The tokens inside the parentheses, if any.
    pub args: Option<TokenStream>,
}

impl Meta {
    /// Parses the args with `parser`.
    pub fn parse_args_with<P: syn::parse::Parser>(&self, parser: P) -> Result<P::Output> {
        parser.parse2(self.args.clone().unwrap_or_default())
    }
}

impl Parse for Meta {
    fn parse(input: ParseStream) -> Result<Self> {
        let path = Path::parse_mod_style(input)?;
        let args = if input.peek(syn::token::Paren) {
            let content;
            syn::parenthesized!(content in input);
            Some(content.parse()?)
        } else {
            None
        };
        Ok(Meta { path, args })
    }
}

impl ToTokens for Meta {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let p = &self.path;
        match &self.args {
            Some(a) => tokens.extend(quote! { #p(#a) }),
            None => tokens.extend(quote! { #p }),
        }
    }
}

/// `KEY => [META] { ITEM }`
#[derive(Clone, Debug)]
pub struct Entry {
    /// The continuation that produced this entry, as written in the list.
    pub key: Cont,
    /// The META elements: checks, `meta =`, `mock(..)`, `type_leak(..)`.
    pub meta: Vec<Meta>,
    /// The raw item tokens.
    pub item: TokenStream,
}

impl Entry {
    /// The payload parsed as an item.
    pub fn item(&self) -> Result<syn::Item> {
        syn::parse2(self.item.clone())
    }

    /// The path of the `mock(path)` META element, if there is one: the item stands
    /// in for the item at that path.
    pub fn mock(&self) -> Option<Path> {
        self.meta
            .iter()
            .find(|m| m.path.is_ident("mock"))
            .and_then(|m| syn::parse2(m.args.clone()?).ok())
    }

    /// The first META element whose last path segment is `name`. Use it to read
    /// a `meta = lib::info(..)` or a check.
    pub fn find_meta(&self, name: &str) -> Option<&Meta> {
        self.meta
            .iter()
            .find(|m| m.path.segments.last().map_or(false, |s| s.ident == name))
    }

    /// The META element that announce writes as `name(..)`: only the bare `name`, so a user
    /// element `lib::name(..)` is not taken for it.
    fn reserved_meta(&self, name: &str) -> Option<&Meta> {
        self.meta.iter().find(|m| m.path.is_ident(name))
    }

    /// The `type_leak(..)` META of an entry announced with `repeater = ..`; `None` for one without
    /// (it has no such element: `#[announce]` reported what a table would carry at the
    /// definition). Unknown keys are ignored. The errors of type-leak that the table has are not
    /// reported here: [`item_resolved`](Self::item_resolved) reports them.
    pub fn type_leak(&self) -> Result<Option<TypeLeak>> {
        let m = match self.reserved_meta("type_leak") {
            Some(m) => m,
            None => return Ok(None),
        };
        syn::parse2(m.to_token_stream()).map(Some)
    }

    /// The item as a callback emits it: with a table ([`type_leak`](Self::type_leak)) the item
    /// with its entries written through the repeater, or an error if the table has errors of
    /// type-leak that remain; without a table, the item as written.
    ///
    /// Each such type is a call of the macro of the repeater module (`NAME_proj!`), which expands
    /// to `<HOST as REPEATER::RepeaterN<..>>::Type`. For a type that names `Self`, `HOST` is
    /// `Self`, which holds where `Self` is the type that the definer's impl is for (the
    /// definer's own struct, enum or union, or an implementor of its trait). A copy that is
    /// another type, as one in another crate is, writes the definer's type instead: type-leak's
    /// `Visitor::with_self` on the table.
    ///
    /// The errors are those that the copy writes: it visits a copy of the item, then ends with
    /// type-leak's `Referrer::finish`.
    ///
    /// To use an item with errors anyway, read the table with [`type_leak`](Self::type_leak) and
    /// use type-leak's API on its [`referrer`](TypeLeak::referrer): `assume` a rule, then
    /// `Referrer::visitor` on the item, then `finish`. Or have `announce::same_context!` in front
    /// of the callback in the chain, which accepts them in the module of the item.
    ///
    /// ```
    /// # use announce_core as announce;
    /// # use announce::format::Input;
    /// # use template_quote::quote;
    /// # let input: Input = syn::parse_quote! { [cb!] a::S! => [] { pub struct S { pub a: u8 } } };
    /// # let mut out = proc_macro2::TokenStream::new();
    /// for entry in input.entries_in_order() {
    ///     let item = entry.item_resolved()?;
    ///     out.extend(quote! { #item });
    /// }
    /// # assert_eq!(out.to_string(), "pub struct S { pub a : u8 }");
    /// # Ok::<(), syn::Error>(())
    /// ```
    pub fn item_resolved(&self) -> Result<syn::Item> {
        let mut item = self.item()?;
        if let Some(table) = self.type_leak()? {
            table.resolve_into(&mut item)?;
        }
        Ok(item)
    }

    /// The attribute names that the definition's checks own: the `attrs(..)` META
    /// element (empty without one). The definer removed these attributes from the
    /// item it emitted, but they are still in [`item`](Self::item), where a
    /// callback can read them ([`OwnedAttrs::find`]).
    ///
    /// A callback that emits the item itself must remove them first, because rustc
    /// rejects an attribute that no macro declares. Use
    /// [`item_without_owned_attrs`](Self::item_without_owned_attrs).
    pub fn owned_attrs(&self) -> OwnedAttrs {
        owned_from_metas(&self.meta)
    }

    /// The payload parsed as an item, without the owned attributes: the item as the
    /// definer emitted it. The same as [`item`](Self::item) when the definition has
    /// no owned attributes.
    pub fn item_without_owned_attrs(&self) -> Result<syn::Item> {
        let mut item = self.item()?;
        self.owned_attrs().strip(&mut item)?;
        Ok(item)
    }
}

impl Parse for Entry {
    fn parse(input: ParseStream) -> Result<Self> {
        let key = input.parse()?;
        input.parse::<Token![=>]>()?;
        let meta_content;
        syn::bracketed!(meta_content in input);
        let meta: Punctuated<Meta, Token![,]> = Punctuated::parse_terminated(&meta_content)?;
        let item_content;
        syn::braced!(item_content in input);
        Ok(Entry {
            key,
            meta: meta.into_iter().collect(),
            item: item_content.parse()?,
        })
    }
}

impl ToTokens for Entry {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let (key, meta, item) = (&self.key, &self.meta, &self.item);
        tokens.extend(quote! { #key => [ #(#meta),* ] { #item } });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::Input;
    use crate::test_util::s;

    #[test]
    fn entries_know_the_attributes_their_checks_own() {
        let input: Input = syn::parse_quote! {
            [cb!]
            a::F! => [x::check, attrs(my_lib, other), m::info(1), attrs(other, third)] {
                #[my_lib(on_item)]
                pub struct F { #[other] pub a: u8, #[third(x)] #[doc = "d"] pub b: u8 }
            }
            a::G! => [] { pub struct G; }
        };
        let owned = input.entries[0].owned_attrs();
        let names: Vec<String> = owned.names().iter().map(|n| n.to_string()).collect();
        assert_eq!(names, ["my_lib", "other", "third"]);
        assert_eq!(owned.find(&input.entries[0].item().unwrap()).len(), 3);
        let stripped = input.entries[0].item_without_owned_attrs().unwrap();
        assert_eq!(s(&stripped), "pubstructF{puba:u8,#[doc=\"d\"]pubb:u8}");
        // Without `attrs(..)` there is nothing to strip.
        assert!(input.entries[1].owned_attrs().is_empty());
        assert_eq!(
            s(input.entries[1].item_without_owned_attrs().unwrap()),
            "pubstructG;"
        );
        // `attrs` is found by its exact name, not as the last segment of a path.
        let input: Input = syn::parse_quote! { [cb!] a::F! => [lib::attrs(x)] { struct F; } };
        assert!(input.entries[0].owned_attrs().is_empty());
    }

    #[test]
    fn meta_parse_args_with_parses_key_value_args() {
        type Pairs = Punctuated<syn::MetaNameValue, Token![,]>;
        let args = |m: &Meta| m.parse_args_with(Pairs::parse_terminated);
        let m: Meta = syn::parse_quote!(lib::info(a = 1, b = "x", c = 1 + 2));
        let nv: Vec<_> = args(&m).unwrap().into_iter().collect();
        assert_eq!(nv.len(), 3);
        assert_eq!(s(&nv[0].path), "a");
        assert_eq!(s(&nv[1].value), "\"x\"");
        assert_eq!(s(&nv[2].value), "1+2");
        // No args: empty list.
        let m: Meta = syn::parse_quote!(lib::info);
        assert!(args(&m).unwrap().is_empty());
        // A flag is an error.
        let m: Meta = syn::parse_quote!(lib::info(a = 1, on));
        assert!(args(&m).is_err());
        // Array expressions are expressions; types are not.
        let m: Meta = syn::parse_quote!(lib::info(xs = [A, B]));
        assert_eq!(args(&m).unwrap().len(), 1);
        let m: Meta = syn::parse_quote!(lib::info(ty = Vec<u8, A>));
        assert!(args(&m).is_err());
    }

    #[test]
    fn meta_args_default_to_empty() {
        let m: Meta = syn::parse_quote!(lib::info);
        assert!(m.args.is_none());
        assert_eq!(s(&m), "lib::info");
        let m: Meta = syn::parse_quote!(lib::info(1, 2));
        assert_eq!(s(&m), "lib::info(1,2)");
    }
}
