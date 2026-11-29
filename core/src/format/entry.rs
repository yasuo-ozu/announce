//! An entry of a chain, [`Entry`], and the elements of its `META`, [`Meta`].

use crate::format::owned::owned_from_metas;
use crate::format::{Cont, TypeLeak};
use crate::same_context::Call;
use proc_macro2::{Ident, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Attribute, Path, Result, Token};
use template_quote::{quote, ToTokens};
use type_leak::ErrorItem;

/// One `META` element: `path` or `path(args)`.
///
/// It is also one check or `meta = ..` entry of `#[announce(..)]` before it is listed
/// (`announce::machinery::Check` is this type). As a check
/// (`#[announce(my_lib::check(args))]`) it runs at the definition, once, with `args` and the item
/// as written (`announce::check::checker`). As a `meta` entry it is only listed in `META`.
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
    /// The raw item tokens, as written at the definition. With a `repeater`, its relative types
    /// are as written: see [`item`](Self::item) before emitting them.
    pub item: TokenStream,
}

impl Entry {
    /// The payload parsed as an item, as written at the definition.
    ///
    /// For an item announced with a `repeater`, this is not the item to emit. Its relative types
    /// (`Local`, `Base`) are as written, so in the code that a callback writes they name what has
    /// that name there: another item, silently, or nothing. The errors that the table carries are
    /// not checked either. To emit the item or compare its types, use
    /// [`item_resolved`](Self::item_resolved). This one is for what the tokens say as written:
    /// names, attributes, the shape of the item. Without a `repeater`, `#[announce]` rejected the
    /// relative types at the definition, so the item names the same types anywhere.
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

    /// The item as a callback emits it: without the attributes that the checks own
    /// ([`item_without_owned_attrs`](Self::item_without_owned_attrs)), and with a table
    /// ([`type_leak`](Self::type_leak)) with its entries written through the repeater, or an
    /// error if the table has errors of type-leak that remain; without a table, the item as
    /// written.
    ///
    /// A callback that needs the owned attributes reads them first, with
    /// [`owned_attributes`](Self::owned_attributes).
    ///
    /// Each such type is a plain trait projection of the repeater module, as type-leak writes it:
    /// `<HOST as $crate::__repeater::Repeater9<(ARGS,), KEY>>::Type`. The definer wrote it into the
    /// table, with `Self` for `HOST` where the entry needs the host and `()` where it does not
    /// ([`types`](TypeLeak::types)); the copy has its own `Self` there
    /// ([`TableProjection`](crate::format::TableProjection)). The docs of
    /// [`SelfRequirement`](type_leak::SelfRequirement) say when a callback writes the definer's
    /// type for `Self` (type-leak's `Visitor::with_self` on the table).
    ///
    /// This matters to a callback that rewrites the copy:
    ///
    /// - The item's own generics are in the types of the copy
    ///   (`<() as Repeater9<(T,), KEY>>::Type`), where a `syn` visitor looks.
    /// - rustc takes a built-in derive (`Debug`, `PartialEq`, ..) on a generic copy: a type has no
    ///   macro in it.
    /// - A crate that copies its own items needs no lint allow: the copy calls no macro.
    ///
    /// The errors are those that the copy writes: it visits a copy of the item, then ends with
    /// type-leak's `Referrer::finish`.
    ///
    /// To use an item with errors anyway, read the table with [`type_leak`](Self::type_leak) and
    /// use type-leak's API on its [`referrer`](TypeLeak::referrer): `assume` a rule, then
    /// `Referrer::visitor` on the item, then `finish`. Or require the module of the definition,
    /// which makes the parts that stay as written right: [`TypeLeak::resolve`] and
    /// [`same_context_check`](Self::same_context_check).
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
        let mut item = self.item_without_owned_attrs()?;
        if let Some(table) = self.type_leak()? {
            table.resolve_into(&mut item)?;
        }
        Ok(item)
    }

    /// The check that the call is in the module of the definition, for the errors of type-leak that
    /// a callback has [`resolve`](TypeLeak::resolve)d the item with: the parts of the errors stay
    /// as written there, and they resolve in the module of the definition only. The result is
    /// items to emit with the copy; they compile only where the call expands in the module of the
    /// definition, and anywhere else report each error.
    ///
    /// `errors` are the errors that `TypeLeak::resolve` returned (`&ReferrerError` derefs to
    /// `&[ErrorItem]`). It emits one check for each distinct error: the errors with the same
    /// message and reason are one. No errors give no tokens. It is an error if the entry has no
    /// table ([`type_leak`](Self::type_leak)): the check is made of what the table has.
    ///
    /// ```
    /// # use announce_core as announce;
    /// # use announce::format::Input;
    /// # use proc_macro2::TokenStream;
    /// # use template_quote::quote;
    /// # let meta = {
    /// #     let mut leaker = type_leak::Leaker::new();
    /// #     let item: syn::ItemStruct = syn::parse_quote! { struct S<T: Base>(T, Local); };
    /// #     let context = leaker.intern_struct(&item);
    /// #     let repeater = syn::parse_quote!(crate::__repeater);
    /// #     announce::format::TypeLeak::new(repeater, 7, context, leaker.into_referrer()).meta()
    /// # };
    /// # let input: Input = syn::parse_quote! {
    /// #     [cb!] a::S! => [#meta] { struct S<T: Base>(T, Local); }
    /// # };
    /// # let mut out = TokenStream::new();
    /// for entry in input.entries_in_order() {
    ///     let mut item = entry.item_without_owned_attrs()?;
    ///     let mut check = TokenStream::new();
    ///     if let Some(table) = entry.type_leak()? {
    ///         // The entries go through the repeater; the parts of the errors stay as written.
    ///         if let Err(errors) = table.resolve(&mut item) {
    ///             check = entry.same_context_check(&errors)?;
    ///         }
    ///     }
    ///     out.extend(quote! { #check #item });
    /// }
    /// # let out = out.to_string();
    /// # assert!(out.starts_with("const _ : () ="), "{}", out);
    /// # assert!(out.contains("InModuleOf_S") && out.contains("struct S < T : Base >"), "{}", out);
    /// # assert!(!out.contains(", Local"), "{}", out);
    /// # Ok::<(), syn::Error>(())
    /// ```
    ///
    /// # What the check is
    ///
    /// It needs the definition to be announced with a `repeater`. Where the definition has errors
    /// in its table, `#[announce]` puts a private marker next to the item, and the check asks it
    /// where the call is. The check names only items of the repeater module, so it needs no path
    /// to `announce` where it is emitted, and the definer needs no more than `define_repeater!`.
    ///
    /// What decides is the module where the call expands, not how the name of the trampoline got
    /// there. For a call in the body of a `macro_rules!` macro that is the module of the
    /// invocation, not the module that defines the macro. A module that imports the trampoline
    /// with `use` is outside, even when the names the errors use are in scope in it.
    ///
    /// - In the module of the definition the check compiles. So it does in the function bodies and
    ///   the blocks of the module.
    /// - A submodule is outside, also one with `use super::*`. A name of the definition can be in
    ///   scope there while a local item shadows it, and the copy would bind the wrong item.
    /// - Any other module, and any other crate, is outside.
    ///
    /// In the module of the definition the check does not make the parts right in a function body
    /// or a block. An item declared there with the same name as a name that the errors use (the
    /// `Base` of `T: Base`) is what the copy uses, not the definition's. That is the gap that
    /// remains.
    ///
    /// An error is reported once for each distinct error, at its syntax in the definition (all
    /// of it underlined), in type-leak's words and with the call as a note. For a call to
    /// `m::Item!` outside `m`, where `Item<T: Base>` is the definition:
    ///
    /// ```text
    /// error[E0277]: `Base` is a trait path, and a Repeater carries types only
    ///   --> src/lib.rs:8:24
    ///    |
    ///  8 |     pub struct Item<T: Base>(pub T);
    ///    |                        ^^^^
    ///    |                        |
    ///    |                        `announce_check::Elsewhere` doesn't satisfy the trait bound
    ///    |                        relative path: resolves only in the module of `m::Item`
    ///    |
    ///    = help: the trait `announce_check::InModuleOf_Item` is not implemented for `announce_check::Elsewhere`
    ///    = note: `m::Item` is used outside its module `m`
    ///    = note: write `Base` with an absolute path (`crate::Base` for this crate, `::other::Base` for another crate)
    /// note: required by a bound in `announce_check::Check::used_outside_its_module`
    /// ```
    ///
    /// The texts need Rust 1.78 (`#[diagnostic::on_unimplemented]`), and 1.85 shortens the error
    /// (`#[diagnostic::do_not_recommend]`); the details depend on the rustc. On older versions it
    /// is still an error, with rustc's own words. The attributes do not resolve in a
    /// `#[no_implicit_prelude]` module, so the check does not compile there.
    ///
    /// # Where to emit it
    ///
    /// The check is a `const _` item. Emit it in item or statement position, in front of the
    /// copy. In expression position wrap it in a block with the value:
    /// `{ #check #value }`. Never put it inside an `impl` or a `trait` block, which cannot hold
    /// it: emit it at module level beside the impl. (The answer depends only on the module where
    /// the call expands, so a call in the impl that has no check is as good.)
    pub fn same_context_check(&self, errors: &[ErrorItem]) -> Result<TokenStream> {
        if errors.is_empty() {
            return Ok(TokenStream::new());
        }
        let table = self.type_leak()?.ok_or_else(|| {
            let path = self.key.path();
            syn::Error::new_spanned(
                &path,
                format!(
                    "announce: `same_context_check` needs the `type_leak(..)` table of the \
                     entry `{}!`, which has none: its definition has no `repeater`",
                    path.to_token_stream().to_string().replace(' ', "")
                ),
            )
        })?;
        Ok(Call::new(self, &table).checks(errors))
    }

    /// The attribute names that the definition's checks own: the `attrs(..)` META
    /// element (empty without one). A name is listed once, in the order of first use. The
    /// definer removed the attributes with these names from the item it emitted, but they are
    /// still in [`item`](Self::item), where [`owned_attributes`](Self::owned_attributes) reads
    /// them. [What a name matches](crate::check#what-an-owned-name-matches) is in the docs of
    /// `announce::check`.
    ///
    /// A callback that emits the item itself must remove them first, because rustc
    /// rejects an attribute that no macro declares. Use
    /// [`item_resolved`](Self::item_resolved), which also writes the types through the
    /// repeater, or, for an item without a `repeater`,
    /// [`item_without_owned_attrs`](Self::item_without_owned_attrs).
    pub fn owned_attrs(&self) -> Vec<Ident> {
        owned_from_metas(&self.meta).names().to_vec()
    }

    /// The owned attributes in the item ([`item`](Self::item)), in source order: what a
    /// callback reads. Read what they contain with syn (`Attribute::parse_nested_meta`). It is
    /// an error if the payload is not an item. Empty if the definition owns no names.
    pub fn owned_attributes(&self) -> Result<Vec<Attribute>> {
        Ok(owned_from_metas(&self.meta).find(&self.item()?))
    }

    /// The payload parsed as an item, without the owned attributes: the item as the
    /// definer emitted it. The same as [`item`](Self::item) when the definition has
    /// no owned attributes. The types are as written, as in [`item`](Self::item): with a
    /// `repeater`, emit [`item_resolved`](Self::item_resolved), which does this and writes them
    /// through the repeater.
    pub fn item_without_owned_attrs(&self) -> Result<syn::Item> {
        let mut item = self.item()?;
        owned_from_metas(&self.meta).strip(&mut item)?;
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
        let names: Vec<String> = input.entries[0]
            .owned_attrs()
            .iter()
            .map(|n| n.to_string())
            .collect();
        assert_eq!(names, ["my_lib", "other", "third"]);
        assert_eq!(input.entries[0].owned_attributes().unwrap().len(), 3);
        let stripped = input.entries[0].item_without_owned_attrs().unwrap();
        assert_eq!(s(&stripped), "pubstructF{puba:u8,#[doc=\"d\"]pubb:u8}");
        // Without `attrs(..)` there is nothing to strip.
        assert!(input.entries[1].owned_attrs().is_empty());
        assert!(input.entries[1].owned_attributes().unwrap().is_empty());
        assert_eq!(
            s(input.entries[1].item_without_owned_attrs().unwrap()),
            "pubstructG;"
        );
        // `attrs` is found by its exact name, not as the last segment of a path.
        let input: Input = syn::parse_quote! { [cb!] a::F! => [lib::attrs(x)] { struct F; } };
        assert!(input.entries[0].owned_attrs().is_empty());
    }

    #[test]
    fn item_resolved_is_the_item_without_the_owned_attributes() {
        // Without a table it is `item_without_owned_attrs`; `item` keeps the attributes, for a
        // callback that reads them.
        let input: Input = syn::parse_quote! {
            [cb!] a::S! => [attrs(my_lib)] {
                #[my_lib(on_item)] #[derive(Debug)]
                pub struct S { #[my_lib(skip)] pub a: u8, pub b: Local }
            }
        };
        let entry = &input.entries[0];
        let resolved = s(entry.item_resolved().unwrap());
        assert_eq!(resolved, s(entry.item_without_owned_attrs().unwrap()));
        assert_eq!(resolved, "#[derive(Debug)]pubstructS{puba:u8,pubb:Local}");
        assert_eq!(entry.owned_attributes().unwrap().len(), 2);

        let meta = {
            let mut leaker = type_leak::Leaker::new();
            let item: syn::ItemStruct = syn::parse_quote! { pub struct S { a: u8, b: Local } };
            let context = leaker.intern_struct(&item);
            let repeater = syn::parse_quote!(crate::__repeater);
            TypeLeak::new(repeater, 7, context, leaker.into_referrer()).meta()
        };
        let input: Input = syn::parse_quote! {
            [cb!] a::S! => [attrs(my_lib), #meta] {
                #[my_lib(on_item)] #[derive(Debug)]
                pub struct S { #[my_lib(skip)] pub a: u8, pub b: Local }
            }
        };
        let resolved = s(input.entries[0].item_resolved().unwrap());
        assert!(!resolved.contains("my_lib"), "{}", resolved);
        assert!(
            resolved.starts_with("#[derive(Debug)]pubstructS"),
            "{}",
            resolved
        );
        assert!(!resolved.contains("b:Local"), "{}", resolved);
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
        let m: Meta = syn::parse_quote!(lib::info);
        assert!(args(&m).unwrap().is_empty());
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
