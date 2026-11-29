//! The table of an entry announced with `#[announce(repeater = ..)]`: the
//! `type_leak(..)` META.
//!
//! The definer analyses the item with [`type_leak`] and sends the resulting [`Referrer`] to the
//! consumer inside META, with the type that a copy writes for each of its entries. The consumer
//! parses it back and rewrites the payload with it ([`Referrer::visitor`], through the
//! [`TableProjection`]).
//!
//! [`TypeLeak`] is only the parsed META. It has no methods for the errors or for the
//! rewriting: a callback uses type-leak's API on its fields, or
//! [`Entry::item_resolved`](crate::format::Entry::item_resolved), which does it in one call.
//!
//! The use-site arguments of a replacement come from [`Referrer::complete_args`], the
//! definer's impls from [`Referrer::repeater_impls`].

use crate::leak::projection;
use proc_macro2::{Ident, Literal, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::visit_mut::{self, VisitMut};
use syn::{
    parse_quote, Error, Item, ItemImpl, Path, Result, Token, Type, TypeParamBound, TypeParen,
    TypePath, TypeTraitObject,
};
use template_quote::quote;
use type_leak::repeater::{DigitProjectionError, Projection};
use type_leak::{Context, ContextId, EntryId, Referrer};

/// Type table of an entry announced with `#[announce(repeater = ..)]`, from
/// [`Entry::type_leak`](crate::format::Entry::type_leak).
///
/// The payload is the original item. The definer numbered its relative types: the
/// *entries* `0, 1, ..` of the [`referrer`](Self::referrer), as type-leak defines them
/// ([`Referrer`]).
///
/// type-leak writes the entry `ix` in a copy as a plain trait projection of the repeater module,
/// `<HOST as $crate::__repeater::Repeater9<(ARGS), KEY>>::Type`
/// ([`type_leak::repeater::DigitProjection`], [`type_leak::repeater::Projection::type_of`]). It resolves from any
/// crate. The definer writes that type of each entry into the META, with `Self` for the host
/// ([`types`](Self::types)), and the [`projection`](Self::projection) of the table writes it in a
/// copy with the `Self` of the copy. The bodies of provided trait methods are not analysed, so
/// nothing carries what they name (see "What is not checked" in the docs of
/// `announce::announce`).
///
/// The META element is
///
/// ```text
/// type_leak(repeater = $crate::__repeater, id = 42u64, context = 0, referrer = [ .. ],
///           types = [0 => <() as $crate::__repeater::Repeater9<(), KEY>>::Type, ..])
/// ```
///
/// `referrer` is the `type_leak::Referrer` of the item in type-leak's own token format. It is
/// opaque to announce: do not parse it yourself. A version of type-leak with another
/// [format version](Referrer::FORMAT_VERSION) is an error that says by which `announce` the
/// definition was announced (the format of `announce` 0.2 is 14). `context` is the top-level
/// `ContextId` of the item in it, where a callback rewrites the item. `types` has the type of
/// each entry of the `referrer`, by the number of the entry; it is left out where the `referrer`
/// has no entry, and reading the META is an error if an entry has no type. `repeater` and `id`
/// are for [`Entry::same_context_check`](crate::format::Entry::same_context_check). The element
/// is there for every definition with `repeater = ..`, with errors in the `referrer` or without.
/// A definition without a `repeater` has no such element. Other keys are ignored when reading
/// with `syn::parse2::<TypeLeak>(meta)`.
///
/// A callback calls `Entry::item_resolved`. To decide on the errors first, it uses type-leak's
/// API on the field: [`assume`](Referrer::assume) with a rule, then the `visitor` (or
/// `complete_args` for a use site) on the item, and [`finish`](Referrer::finish) last. Dropping a
/// referrer that a visit has used, without `finish`, panics if the copy writes an error:
///
/// ```
/// # mod announce { pub use announce_core::*; pub use ::type_leak; }
/// use announce::format::TypeLeak;
/// use syn::visit_mut::VisitMut;
///
/// let meta: proc_macro2::TokenStream = {
///     let mut leaker = announce::type_leak::Leaker::new();
///     let item: syn::ItemStruct = syn::parse_quote! { struct S { a: Local } };
///     let context = leaker.intern_struct(&item);
///     let repeater = syn::parse_quote!(crate::__repeater);
///     TypeLeak::new(repeater, 7, context, leaker.into_referrer()).meta()
/// };
/// let tl: TypeLeak = syn::parse2(meta)?;
/// // Errors of type-leak would be accepted here: `tl.referrer.assume(rule)`.
/// let mut item: syn::Item = syn::parse_quote! { struct S { a: Local } };
/// tl.referrer.visitor(tl.context, &tl.projection()).visit_item_mut(&mut item);
/// // The errors that the copy writes, after the visit.
/// tl.referrer.finish().unwrap();
/// let written = template_quote::ToTokens::to_token_stream(&item).to_string();
/// assert!(written.contains("crate :: __repeater :: Repeater"), "{}", written);
/// assert!(!written.contains("Local"), "{}", written);
/// # Ok::<(), syn::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct TypeLeak {
    /// The path of the repeater module that the definer named (`$crate::__repeater`). It is the
    /// `repeater` of the META, which a definition with a `repeater` always has.
    /// `Entry::same_context_check` has its probe there; the types of the table do not need it.
    pub repeater: Path,
    /// The `id` of the table: the `KEY`'s high half. It is the `id` of the META, which a
    /// definition with a `repeater` always has. `Entry::same_context_check` keys the marker of
    /// the definition with it; the types of the table do not need it.
    pub id: u64,
    /// The top-level context of the item in the [`referrer`](Self::referrer). Reading the META
    /// checks that the referrer has it.
    pub context: ContextId,
    /// The analysis of the item at the definition: the entries and the errors of type-leak that
    /// remain. Entry `ix` is the entry number of the repeater's `KEY`.
    ///
    /// Use type-leak's API on it: `assume(..)` for the errors that you accept, then the visit,
    /// then `finish()`. `Entry::item_resolved` does the visit and `finish()?`, and reports the
    /// errors that the copy writes.
    pub referrer: Referrer,
    /// The type of each entry of the [`referrer`](Self::referrer), as the definer's repeater
    /// writes it with `Self` for the host (`<Self as $crate::__repeater::Repeater9<(), KEY>>::Type`,
    /// or `()` for the host of an entry that needs none). Reading the META checks that every
    /// entry has one.
    pub types: Vec<(EntryId, Type)>,
}

impl TypeLeak {
    /// The table of `referrer`, for the item whose top-level context is `context`, with the path
    /// of the repeater module `repeater` and the `id` of the table. The module has the number of
    /// traits that `define_repeater!` writes (17). The [`types`](Self::types) are written by the
    /// projection that the definer's impls have.
    ///
    /// # Panics
    ///
    /// If `repeater` has arguments.
    pub fn new(repeater: Path, id: u64, context: ContextId, referrer: Referrer) -> Self {
        let projection = projection(&repeater, id);
        let this: Type = parse_quote!(Self);
        let types = (referrer.iter())
            .map(|(entry, _, context)| {
                let written = projection
                    .type_of(&this, context, entry)
                    .expect("`Self` as the host and the context of a Referrer's entry cannot fail");
                (entry, written)
            })
            .collect();
        TypeLeak {
            repeater,
            id,
            context,
            referrer,
            types,
        }
    }

    /// The projection of the table: it writes each entry as its type in [`types`](Self::types),
    /// with the `Self` of the copy ([`TableProjection`]).
    pub fn projection(&self) -> TableProjection<'_> {
        TableProjection { types: &self.types }
    }

    /// Rewrites every leaked type in `item` (the entry's payload) to its projection: the types of
    /// the item then resolve from any crate. The bodies of provided trait methods are not
    /// analysed, so what they name stays as written. The copy is in the scope of the item itself:
    /// every generic by its own name. An empty `Referrer` leaves the item as it is.
    ///
    /// It visits `item` with a clone of the [`referrer`](Self::referrer) and returns
    /// [`Referrer::finish`]: the errors of type-leak that the copy writes, all of them, as one
    /// error. On an `Err` the item is rewritten all the same: its entries go through the
    /// repeater, and the parts of the errors stay as written. A callback that takes them
    /// (`Entry::same_context_check`) has the check in front of the item.
    ///
    /// The referrer keeps what its visitors recorded, and so do its clones. So the second call on
    /// one table sees what the first wrote: read the table again for each item.
    ///
    /// ```
    /// # use announce_core as announce;
    /// # use announce::format::TypeLeak;
    /// # use template_quote::ToTokens;
    /// # let meta = {
    /// #     let mut leaker = type_leak::Leaker::new();
    /// #     let item: syn::ItemStruct = syn::parse_quote! { struct S<T: Base> { t: T, a: Local } };
    /// #     let context = leaker.intern_struct(&item);
    /// #     let repeater = syn::parse_quote!(crate::__repeater);
    /// #     TypeLeak::new(repeater, 7, context, leaker.into_referrer()).meta()
    /// # };
    /// # let table: TypeLeak = syn::parse2(meta)?;
    /// let mut item: syn::Item = syn::parse_quote! { struct S<T: Base> { t: T, a: Local } };
    /// let errors = table.resolve(&mut item).unwrap_err();
    /// // `Base` is the error, as written; `Local` went through the repeater.
    /// assert_eq!(errors.len(), 1);
    /// let out = item.to_token_stream().to_string();
    /// assert!(out.contains("T : Base") && !out.contains("a : Local"), "{}", out);
    /// # Ok::<(), syn::Error>(())
    /// ```
    pub fn resolve(&self, item: &mut Item) -> std::result::Result<(), type_leak::ReferrerError> {
        let referrer = self.referrer.clone();
        referrer
            .visitor(self.context, &self.projection())
            .visit_item_mut(item);
        referrer.finish()
    }

    /// [`resolve`](Self::resolve) for [`Entry::item_resolved`](crate::format::Entry::item_resolved):
    /// an error is a [`syn::Error`] with one error of type-leak for each part, and `item` is as it
    /// was.
    pub(crate) fn resolve_into(&self, item: &mut Item) -> Result<()> {
        let mut copy = item.clone();
        self.resolve(&mut copy)?;
        *item = copy;
        Ok(())
    }

    /// The `type_leak(..)` META element, as the definer writes it.
    pub fn meta(&self) -> TokenStream {
        let (repeater, context, referrer) = (&self.repeater, &self.context, &self.referrer);
        let id = Literal::u64_suffixed(self.id);
        let types = if self.types.is_empty() {
            None
        } else {
            let written: Vec<TokenStream> = (self.types.iter())
                .map(|(entry, ty)| {
                    let entry = Literal::usize_unsuffixed(entry.index());
                    quote! { #entry => #ty }
                })
                .collect();
            Some(quote! { , types = [#(#written),*] })
        };
        quote! {
            type_leak(
                repeater = #repeater, id = #id, context = #context, referrer = [#referrer]
                #types
            )
        }
    }
}

/// The [`Projection`] of a [`TypeLeak`], from [`TypeLeak::projection`]: it writes the entry
/// `entry` as its type in the [`types`](TypeLeak::types) of the table, with `self_ty` for the
/// `Self` of that type. It is what `DigitProjection::type_of` of the definer writes for `self_ty`,
/// as the host is the only place where `Self` stands in that type (and in `&'a Self`).
///
/// A trait object `self_ty` is written in parentheses. One with no lifetime bound (`dyn Tr`) is
/// an [`DigitProjectionError::UnboundedTraitObject`] where `Self` is the referent of a reference
/// (`&'a Self`), as in type-leak: the reference would give the object its own lifetime.
///
/// The table only names the types: [`impl_of`](Projection::impl_of) panics, as the definer writes
/// the impls.
#[derive(Clone, Copy, Debug)]
pub struct TableProjection<'a> {
    pub(crate) types: &'a [(EntryId, Type)],
}

impl Projection for TableProjection<'_> {
    type Error = DigitProjectionError;

    /// The type of `entry` with `self_ty` written for each `Self`.
    ///
    /// # Panics
    ///
    /// If the table has no type for `entry`: its [`TypeLeak`] lacks an entry of its `referrer`.
    /// Reading the META checks that it does not.
    fn type_of(
        &self,
        self_ty: &Type,
        _context: &Context,
        entry: EntryId,
    ) -> std::result::Result<Type, DigitProjectionError> {
        let (_, written) = (self.types.iter().find(|(id, _)| *id == entry)).unwrap_or_else(|| {
            panic!(
                "the `types` of a `TypeLeak` lack the entry {} of its `referrer`",
                entry
            )
        });
        let object = match unwrap_group(self_ty) {
            Type::TraitObject(object) => Some(object),
            _ => None,
        };
        let mut write = WriteSelf {
            host: match object {
                Some(object) => parenthesized(object),
                None => self_ty.clone(),
            },
            unbounded: object.map_or(false, |object| !has_lifetime_bound(object)),
            error: false,
        };
        let mut written = written.clone();
        write.visit_type_mut(&mut written);
        if write.error {
            return Err(DigitProjectionError::UnboundedTraitObject(Box::new(
                self_ty.clone(),
            )));
        }
        Ok(written)
    }

    /// Panics: the table only names the types, and the definer writes the impls.
    fn impl_of(&self, _entry: EntryId, _ty: &Type, _context: &Context) -> ItemImpl {
        panic!("a `TableProjection` writes no impls: the definer of the table does")
    }
}

/// Writes `host` for each type that is `Self`.
struct WriteSelf {
    host: Type,
    /// `host` is a trait object with no lifetime bound.
    unbounded: bool,
    /// `host` is `unbounded` and `Self` is the referent of a reference.
    error: bool,
}

impl VisitMut for WriteSelf {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if is_self(ty) {
            *ty = self.host.clone();
            return;
        }
        if let Type::Reference(reference) = ty {
            if self.unbounded && is_self(&reference.elem) {
                self.error = true;
            }
        }
        visit_mut::visit_type_mut(self, ty);
    }
}

/// Whether `ty` is the type `Self`: no `::`, no qself, one segment and no arguments.
fn is_self(ty: &Type) -> bool {
    matches!(ty, Type::Path(TypePath { qself: None, path }) if path.is_ident("Self"))
}

fn unwrap_group(ty: &Type) -> &Type {
    match ty {
        Type::Group(group) => unwrap_group(&group.elem),
        Type::Paren(paren) => unwrap_group(&paren.elem),
        _ => ty,
    }
}

fn has_lifetime_bound(object: &TypeTraitObject) -> bool {
    (object.bounds.iter()).any(|bound| matches!(bound, TypeParamBound::Lifetime(_)))
}

fn parenthesized(object: &TypeTraitObject) -> Type {
    Type::Paren(TypeParen {
        paren_token: Default::default(),
        elem: Box::new(Type::TraitObject(object.clone())),
    })
}

impl Parse for TypeLeak {
    /// Reads the `type_leak(..)` META element ([`meta`](Self::meta)).
    fn parse(input: ParseStream) -> Result<Self> {
        let (mut repeater, mut id) = (None, None);
        let (mut context, mut referrer) = (None, None);
        let mut types = Vec::new();
        let name = read_element(input, "type_leak", |key, input| {
            match key {
                "repeater" => repeater = Some(input.parse::<Path>()?),
                "id" => id = Some(input.parse::<syn::LitInt>()?.base10_parse::<u64>()?),
                "context" => context = Some(input.parse::<ContextId>()?),
                "referrer" => {
                    let content;
                    syn::bracketed!(content in input);
                    check_format(&content)?;
                    referrer = Some(content.parse::<Referrer>()?);
                    if !content.is_empty() {
                        return Err(content.error("unexpected tokens after the referrer"));
                    }
                }
                "types" => {
                    let content;
                    syn::bracketed!(content in input);
                    types.clear();
                    while !content.is_empty() {
                        let entry = content.parse::<EntryId>()?;
                        content.parse::<Token![=>]>()?;
                        types.push((entry, content.parse::<Type>()?));
                        if !content.is_empty() {
                            content.parse::<Token![,]>()?;
                        }
                    }
                }
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        let (context, referrer) = match (context, referrer) {
            (Some(context), Some(referrer)) => (context, referrer),
            (context, referrer) => {
                let lacks = match (context.is_some(), referrer.is_some()) {
                    (false, true) => "`context`",
                    (true, false) => "`referrer`",
                    _ => "`context` and `referrer`",
                };
                return Err(Error::new(
                    name.span(),
                    format!(
                        "announce: the `type_leak(..)` META has no {}: the definition was \
                         announced by an older `announce`, whose output this version cannot read",
                        lacks
                    ),
                ));
            }
        };
        // `Referrer::visitor` and `complete_args` panic for a context that is not one of its own.
        if !referrer.has_context(context) {
            return Err(Error::new(
                name.span(),
                format!(
                    "announce: the `type_leak(..)` META names the context {}, which its \
                     `referrer` does not have",
                    context
                ),
            ));
        }
        let repeater = need(repeater, &name, "repeater")?;
        let id = need(id, &name, "id")?;
        // The probe of `Entry::same_context_check` writes the path in a `use`.
        if !(repeater.segments.iter()).all(|segment| segment.arguments.is_none()) {
            return Err(Error::new_spanned(
                &repeater,
                "announce: the `repeater` of the `type_leak(..)` META names the module \
                 without arguments",
            ));
        }
        // `TableProjection::type_of` panics for an entry with no type.
        for (entry, ..) in referrer.iter() {
            if !types.iter().any(|(typed, _)| *typed == entry) {
                return Err(Error::new(
                    name.span(),
                    format!(
                        "announce: the `type_leak(..)` META has no type for the entry {}",
                        entry
                    ),
                ));
            }
        }
        Ok(TypeLeak {
            repeater,
            id,
            context,
            referrer,
            types,
        })
    }
}

/// The formats of type-leak that `announce` 0.2 writes in `referrer`. `announce-core` 0.2 needs
/// type-leak `0.8.2`, that is `^0.8.2`, so the table is in the format of the type-leak that the
/// definer's crate got: 14 from type-leak 0.8.2, 15 from 0.8.3 (`Referrer::FORMAT_VERSION`).
const FORMATS_OF_ANNOUNCE_0_2: [u32; 2] = [14, 15];

/// Fails with an error of announce if the `referrer` starts with the format tag of another version
/// of type-leak, which is the tag of another version of `announce`: type-leak's own error says
/// "incompatible type-leak" and never names announce. It leaves the tag for the parse of the
/// `Referrer`, which also says what it does with a missing or an unknown tag.
fn check_format(referrer: ParseStream) -> Result<()> {
    let tag = match referrer.fork().parse::<Option<syn::LitStr>>() {
        Ok(Some(tag)) => tag,
        _ => return Ok(()),
    };
    let found: u32 = match tag
        .value()
        .strip_prefix("type-leak-format-")
        .and_then(|number| number.parse().ok())
    {
        Some(found) if found != Referrer::FORMAT_VERSION => found,
        _ => return Ok(()),
    };
    let by = if FORMATS_OF_ANNOUNCE_0_2.contains(&found) {
        "`announce` 0.2"
    } else {
        "another version of `announce`"
    };
    Err(Error::new(
        tag.span(),
        format!(
            "announce: the `type_leak(..)` META has the format {} of type-leak, and this version \
             reads {}: the definition was announced by {}, whose output this version cannot \
             read",
            found,
            Referrer::FORMAT_VERSION,
            by
        ),
    ))
}

/// Reads the META element `name(key = value, ..)`. `value` reads the value of a key and tells
/// whether it knows the key; a key it does not know, with or without a value, is skipped
/// ([`skip_to_comma`]), so a later version can add keys.
fn read_element(
    input: ParseStream,
    name: &str,
    value: impl FnMut(&str, ParseStream) -> Result<bool>,
) -> Result<Ident> {
    let ident: Ident = input.parse()?;
    if ident != name {
        let found = format!("expected `{}(..)`, found `{}`", name, ident);
        return Err(Error::new(ident.span(), found));
    }
    let args;
    syn::parenthesized!(args in input);
    read_keys(&args, value)?;
    Ok(ident)
}

fn read_keys(
    input: ParseStream,
    mut value: impl FnMut(&str, ParseStream) -> Result<bool>,
) -> Result<()> {
    while !input.is_empty() {
        let key = Ident::parse_any(input)?.to_string();
        if input.parse::<Option<Token![=]>>()?.is_none() || !value(&key, input)? {
            skip_to_comma(input)?;
        }
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }
    }
    Ok(())
}

fn need<T>(value: Option<T>, element: &Ident, key: &str) -> Result<T> {
    value.ok_or_else(|| {
        let missing = format!("missing `{}` in the `{}(..)` META", key, element);
        Error::new(element.span(), missing)
    })
}

/// Skips up to the next `,` outside groups and `<..>`, so a type like `Map<K, V>` is one value. A
/// `<` that is never closed (`a < b`) ends at the first `,` that starts the next element (`key =`).
fn skip_to_comma(input: ParseStream) -> Result<()> {
    let (mut depth, mut arrow) = (0usize, false);
    while !input.is_empty() && !(input.peek(Token![,]) && (depth == 0 || element_follows(input))) {
        let c = match input.parse::<TokenTree>()? {
            TokenTree::Punct(p) => Some(p.as_char()),
            _ => None,
        };
        match c {
            Some('<') => depth += 1,
            Some('>') if !arrow => depth = depth.saturating_sub(1),
            _ => {}
        }
        arrow = c == Some('-');
    }
    Ok(())
}

/// Whether the `,` at `input` is followed by the next element: `key =`.
fn element_follows(input: ParseStream) -> bool {
    let rest = input.fork();
    rest.parse::<Token![,]>().is_ok() && rest.peek(Ident::peek_any) && rest.peek2(Token![=])
}

#[cfg(test)]
mod tests {
    use super::*;
    use template_quote::ToTokens;
    use type_leak::{Allow, Leaker};

    fn s(ts: impl template_quote::ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    fn rules() -> impl Allow {
        crate::leak::rules(&crate::options::Options::default())
    }

    fn table_of(item: &Item) -> TypeLeak {
        let mut leaker = Leaker::with_rule(rules());
        leaker.check_values = matches!(item, Item::Trait(_));
        let context = match item {
            Item::Struct(i) => leaker.intern_struct(i),
            Item::Enum(i) => leaker.intern_enum(i),
            Item::Trait(i) => leaker.intern_trait(i),
            _ => panic!("struct, enum or trait"),
        };
        TypeLeak::new(
            syn::parse_quote!(::my::__repeater),
            7,
            context,
            leaker.into_referrer(),
        )
    }

    fn call_of(tl: &TypeLeak, ix: usize) -> String {
        let (entry, _, context) = tl
            .referrer
            .iter()
            .find(|(entry, ..)| entry.index() == ix)
            .unwrap();
        let this: Type = syn::parse_quote!(Self);
        s(tl.projection().type_of(&this, context, entry).unwrap())
    }

    /// The table that a callback reads from the META of `tl`, with no visit recorded.
    fn read(tl: &TypeLeak) -> TypeLeak {
        syn::parse2(tl.meta()).unwrap()
    }

    fn resolved(tl: &TypeLeak, item: &Item) -> Item {
        let mut item = item.clone();
        read(tl).resolve_into(&mut item).unwrap();
        item
    }

    /// The text of `types = [..]` in the META of `tl`.
    fn types_text(tl: &TypeLeak) -> String {
        let written: Vec<String> = (tl.types.iter())
            .map(|(entry, ty)| format!("{} => {}", entry.index(), ty.to_token_stream()))
            .collect();
        written.join(", ")
    }

    fn entries(tl: &TypeLeak) -> Vec<(EntryId, Type)> {
        (tl.referrer.iter())
            .map(|(entry, ty, _)| (entry, ty.clone()))
            .collect()
    }

    fn lookup(tl: &TypeLeak, ty: Type) -> Option<usize> {
        entries(tl)
            .into_iter()
            .find(|(_, t)| *t == ty)
            .map(|(ix, _)| ix.index())
    }

    #[test]
    fn meta_ignores_unknown_keys() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local } });
        let meta = tl.meta().to_string();
        let with_extra = meta.replace("id = 7u64", "id = 7u64, future = [1, 2], other");
        assert!(syn::parse_str::<TypeLeak>(&with_extra).is_ok());
        // An unknown value that is not a type ends at the `,` before the next key.
        let unclosed = meta.replace("id = 7u64", "cmp = a < b, id = 7u64");
        assert!(syn::parse_str::<TypeLeak>(&unclosed).is_ok());
    }

    #[test]
    fn an_old_meta_gets_an_error_that_names_what_is_missing_and_announce() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local } });
        let meta = format!(
            "type_leak(repeater = ::my::__repeater, id = 7u64, context = {}, referrer = [{}], \
             types = [{}])",
            tl.context,
            s(&tl.referrer),
            types_text(&tl)
        );
        let err = |src: &str| syn::parse_str::<TypeLeak>(src).unwrap_err().to_string();
        let message = err(&meta.replace(&format!("context = {}, ", tl.context), ""));
        assert!(message.contains("has no `context`:"), "{}", message);
        assert!(message.contains("older `announce`"), "{}", message);
        let message = err(&meta.replace("referrer = [", "other = ["));
        assert!(message.contains("has no `referrer`:"), "{}", message);
        let message = err("type_leak(repeater = ::my::R, id = 7u64, generics = [()])");
        assert!(
            message.contains("has no `context` and `referrer`:"),
            "{}",
            message
        );

        // announce 0.2 wrote all the keys, with the table in format 14 (type-leak 0.8.2) or 15
        // (0.8.3). The error is announce's, not type-leak's "incompatible type-leak".
        let v02 = "type_leak(repeater = ::my::wire::Repeater, id = 42u64, context = 0, \
                   referrer = [\"type-leak-format-14\" (Meters)])";
        for format in [14, 15] {
            let message = err(&v02.replace("format-14", &format!("format-{}", format)));
            assert!(
                message.contains("announced by `announce` 0.2"),
                "{}",
                message
            );
            assert!(
                message.contains(&format!("the format {} of type-leak", format)),
                "{}",
                message
            );
            assert!(
                message.contains(&format!("reads {}:", Referrer::FORMAT_VERSION)),
                "{}",
                message
            );
            assert!(message.contains("cannot read"), "{}", message);
            assert!(!message.contains("incompatible"), "{}", message);
        }
        let current = Referrer::FORMAT_VERSION;
        for other in [3, 13, 16, current - 1, current + 1] {
            let message = err(&v02.replace("format-14", &format!("format-{}", other)));
            assert!(
                message.contains("announced by another version of `announce`"),
                "{}",
                message
            );
            assert!(
                message.contains(&format!("format {} of", other)),
                "{}",
                message
            );
        }
        // The tag of this version reads fine; a missing or unknown tag is type-leak's own error.
        assert!(syn::parse_str::<TypeLeak>(&meta).is_ok());
        let message = err(&v02.replace("\"type-leak-format-14\"", "\"other\""));
        assert!(message.contains("an unrecognized tag"), "{}", message);
        let message = err(&v02.replace("\"type-leak-format-14\" ", ""));
        assert!(message.contains("no format tag"), "{}", message);
    }

    #[test]
    fn the_keys_and_the_name_of_the_element_are_checked() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local } });
        let (referrer, context, types) = (s(&tl.referrer), tl.context, types_text(&tl));
        let meta = |repeater: &str, id: &str, extra: &str| {
            format!(
                "type_leak({} {} context = {}, referrer = [{} {}], types = [{}])",
                repeater, id, context, referrer, extra, types
            )
        };
        let (r, i) = ("repeater = ::my::__repeater,", "id = 7u64,");
        assert!(syn::parse_str::<TypeLeak>(&meta(r, i, "")).is_ok());
        let err = |src: String| syn::parse_str::<TypeLeak>(&src).unwrap_err().to_string();
        // Both are needed: announce writes the element for a definition with a `repeater` only.
        assert!(err(meta("", i, "")).contains("missing `repeater`"));
        assert!(err(meta(r, "", "")).contains("missing `id`"));
        let none = err(meta("", "", ""));
        assert!(none.contains("missing `repeater`"), "{}", none);
        assert!(err(meta(r, i, "extra")).contains("unexpected tokens after the referrer"));
        // The id is the high half of the `KEY`, a `u64`.
        assert!(err(meta(r, "id = 18446744073709551616u64,", "")).contains("too large"));
        let msg = err(meta(r, i, "").replace("type_leak(", "other_element("));
        assert!(msg.contains("expected `type_leak(..)`, found `other_element`"));
        let src = meta(r, i, "").replace(&format!("context = {},", context), "");
        assert!(err(src).contains("has no `context`: the definition was announced by an older"));
        // The probe of the same-context check writes the path in a `use`.
        let message = err(meta("repeater = ::my::__repeater<u8>,", i, ""));
        assert!(
            message.contains("names the module without arguments"),
            "{}",
            message
        );
        // The context is one of the referrer's: another is an error at reading, not a panic where
        // the table is applied.
        let src = meta(r, i, "").replace(&format!("context = {},", context), "context = 9,");
        let message = err(src);
        assert!(message.contains("names the context 9"), "{}", message);
        assert!(message.contains("`referrer` does not have"), "{}", message);
    }

    #[test]
    fn the_meta_has_the_types_and_reads_them_back() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local, b: Other<Local> } });
        assert_eq!(tl.types.len(), 2);
        let text = s(tl.meta());
        assert!(
            text.starts_with("type_leak(repeater=::my::__repeater,id=7u64,context="),
            "{}",
            text
        );
        assert!(!text.contains("traits"), "{}", text);
        // The entries are numbered in the META as the referrer numbers them, and the types are
        // those that the definer's projection writes for `Self`.
        let projection = crate::leak::projection(&tl.repeater, 7);
        let written: Vec<String> = tl
            .referrer
            .iter()
            .map(|(entry, _, context)| {
                let ty = projection
                    .type_of(&syn::parse_quote!(Self), context, entry)
                    .unwrap();
                format!("{}=>{}", entry.index(), s(ty))
            })
            .collect();
        assert!(
            text.contains(&format!("types=[{}]", written.join(","))),
            "{}",
            text
        );
        assert!(
            text.contains("0=><()as::my::__repeater::Repeater"),
            "{}",
            text
        );
        let read: TypeLeak = syn::parse_str(&text).unwrap();
        assert_eq!(s(&read.repeater), "::my::__repeater");
        assert_eq!(read.id, 7);
        assert_eq!(read.types, tl.types);
        assert_eq!(s(read.meta()), text);
        // A missing key is an empty list; so is the table of an item with no entry.
        let none = table_of(&syn::parse_quote! { struct S { a: u8 } });
        assert!(none.types.is_empty());
        let text = s(none.meta());
        assert!(!text.contains("types"), "{}", text);
        assert!(syn::parse_str::<TypeLeak>(&text).unwrap().types.is_empty());
    }

    #[test]
    fn an_entry_without_a_type_is_an_error_at_reading() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local, b: Other<Local> } });
        let (referrer, context) = (s(&tl.referrer), tl.context);
        let all: Vec<String> = (tl.types.iter())
            .map(|(entry, ty)| format!("{} => {}", entry.index(), ty.to_token_stream()))
            .collect();
        let meta = |types: &str| {
            format!(
                "type_leak(repeater = ::my::__repeater, id = 7u64, context = {}, \
                 referrer = [{}] {})",
                context, referrer, types
            )
        };
        let err = |src: String| syn::parse_str::<TypeLeak>(&src).unwrap_err().to_string();
        let both = format!(", types = [{}]", all.join(", "));
        assert_eq!(
            syn::parse_str::<TypeLeak>(&meta(&both)).unwrap().types,
            tl.types
        );
        let one = format!(", types = [{}]", all[0]);
        assert_eq!(
            err(meta(&one)),
            "announce: the `type_leak(..)` META has no type for the entry 1"
        );
        let other = format!(", types = [{}]", all[1]);
        assert!(err(meta(&other)).ends_with("no type for the entry 0"));
        // No `types` is no type at all.
        assert!(err(meta("")).ends_with("no type for the entry 0"));
        // A type of a number that is no entry is kept, and does no harm.
        let more = format!(", types = [{}, 5 => ()]", all.join(", "));
        assert_eq!(
            syn::parse_str::<TypeLeak>(&meta(&more))
                .unwrap()
                .types
                .len(),
            3
        );
        // The number is an entry id, and what follows it is a type.
        assert!(err(meta(&both.replace("0 =>", "0u8 =>"))).contains("entry id"));
        assert!(err(meta(", types = [0 => ]")).contains("expected"));
    }

    /// A trait whose first entry needs `Self: 'a`: the host in its arguments is `&'a Self`. The
    /// second needs no host.
    fn outliving() -> TypeLeak {
        table_of(&syn::parse_quote! {
            trait Tr { fn f<'a>(&'a self) -> Rel<&'a Self>; fn g(&self) -> Other<u8>; }
        })
    }

    /// What the definer's projection writes for `host`, for each entry.
    fn written_by_the_definer(tl: &TypeLeak, host: &Type) -> Vec<Result<String>> {
        let projection = crate::leak::projection(&tl.repeater, tl.id);
        (tl.referrer.iter())
            .map(|(entry, _, context)| {
                projection
                    .type_of(host, context, entry)
                    .map(s)
                    .map_err(Error::from)
            })
            .collect()
    }

    fn written_by_the_table(tl: &TypeLeak, host: &Type) -> Vec<Result<String>> {
        let read = read(tl);
        (read.referrer.iter())
            .map(|(entry, _, context)| {
                read.projection()
                    .type_of(host, context, entry)
                    .map(s)
                    .map_err(Error::from)
            })
            .collect()
    }

    #[test]
    fn the_table_writes_what_the_definers_projection_writes() {
        let tl = outliving();
        assert!(
            tl.types.iter().any(|(_, ty)| s(ty).contains("&'aSelf")),
            "an entry has `&'a Self`: {:?}",
            tl.types.iter().map(|(_, ty)| s(ty)).collect::<Vec<_>>()
        );
        assert!(tl.types.iter().any(|(_, ty)| s(ty).starts_with("<()as")));
        for host in [
            "Self",
            "Foo<u8>",
            "::p::Foo<'a, u8>",
            "[u8; 4]",
            "&'static str",
        ] {
            let host: Type = syn::parse_str(host).unwrap();
            let (table, definer) = (
                written_by_the_table(&tl, &host),
                written_by_the_definer(&tl, &host),
            );
            assert_eq!(table.len(), 2);
            for (table, definer) in table.into_iter().zip(definer) {
                assert_eq!(table.unwrap(), definer.unwrap(), "{}", s(&host));
            }
        }
        let host: Type = syn::parse_quote!(Foo<u8>);
        let written = written_by_the_table(&tl, &host);
        assert!(written
            .iter()
            .any(|w| w.as_ref().unwrap().contains("<Foo<u8>as")));
        assert!(written
            .iter()
            .all(|w| !w.as_ref().unwrap().contains("Self")));
    }

    #[test]
    fn a_trait_object_host_is_in_parentheses_and_needs_a_bound_under_a_reference() {
        let tl = outliving();
        let texts = |host: &Type| -> Vec<std::result::Result<String, String>> {
            let written = written_by_the_table(&tl, host);
            written
                .into_iter()
                .map(|w| w.map_err(|e| e.to_string()))
                .collect()
        };
        let bounded: Type = syn::parse_quote!(dyn Tr + 'a);
        let written = texts(&bounded);
        let first = written[0].clone().unwrap();
        assert!(
            first.starts_with("<(dynTr+'a)as::my::__repeater::Repeater"),
            "{}",
            first
        );
        // The same object is the referent of the reference, in parentheses once.
        assert!(first.contains("(&'a(),&'a(dynTr+'a)),"), "{}", first);
        // An entry that needs no host has none.
        let second = written_by_the_definer(&tl, &bounded).remove(1).unwrap();
        assert_eq!(written[1], Ok(second));
        // Parentheses or a group around the object are the one pair.
        for wrapped in ["((dyn Tr + 'a))", "(dyn Tr + 'a)"] {
            assert_eq!(
                texts(&syn::parse_str(wrapped).unwrap()),
                written,
                "{}",
                wrapped
            );
        }
        // No lifetime bound: as the referent of a reference it would take the lifetime of the
        // reference, which is an error here as it is in type-leak. Elsewhere it is as bounded.
        let unbounded: Type = syn::parse_quote!(dyn Tr);
        let written = texts(&unbounded);
        let error = written[0].clone().unwrap_err();
        assert!(
            error.contains("the trait object `dyn Tr` has no lifetime bound"),
            "{}",
            error
        );
        assert_eq!(
            written_by_the_definer(&tl, &unbounded)[0]
                .as_ref()
                .unwrap_err()
                .to_string(),
            error
        );
        assert_eq!(written[1], texts(&bounded)[1]);
        let (entry, _, context) = tl.referrer.iter().next().unwrap();
        match tl.projection().type_of(&unbounded, context, entry) {
            Err(DigitProjectionError::UnboundedTraitObject(ty)) => assert_eq!(s(*ty), "dynTr"),
            other => panic!("{:?}", other),
        }
        let hosted = table_of(&syn::parse_quote! { trait Tr { fn f(&self) -> Rel<Self>; } });
        let (entry, _, context) = hosted.referrer.iter().next().unwrap();
        let written = hosted
            .projection()
            .type_of(&unbounded, context, entry)
            .unwrap();
        assert!(
            s(&written).starts_with("<(dynTr)as::my::__repeater::Repeater"),
            "{}",
            s(&written)
        );
    }

    #[test]
    #[should_panic(expected = "lack the entry 0 of its `referrer`")]
    fn a_table_that_lacks_an_entry_panics_where_it_writes_it() {
        let mut tl = table_of(&syn::parse_quote! { struct S { a: Local } });
        tl.types.clear();
        let (entry, _, context) = tl.referrer.iter().next().unwrap();
        let _ = tl
            .projection()
            .type_of(&syn::parse_quote!(Self), context, entry);
    }

    #[test]
    fn every_remaining_error_is_reported_at_once() {
        let item: Item = syn::parse_quote! {
            struct S<T: Base> { a: Local, b: Wrap<'_>, c: [u8; two!()], t: T }
        };
        let tl = table_of(&item);
        assert_eq!(tl.referrer.errors().len(), 3);
        let mut it = item.clone();
        let err = read(&tl).resolve_into(&mut it).unwrap_err();
        assert_eq!(s(&it), s(&item));
        let all: Vec<String> = err.into_iter().map(|e| e.to_string()).collect();
        assert_eq!(all.len(), 3, "{:?}", all);
        let own: Vec<String> = tl
            .referrer
            .errors()
            .iter()
            .map(|e| Error::from(e.clone()).to_string())
            .collect();
        assert_eq!(all, own);
        assert_eq!(tl.referrer.finish().unwrap_err().len(), 3);
    }

    #[test]
    fn resolve_rewrites_the_item_also_when_it_has_errors() {
        // `Base` is an error: the part stays as written. `Local` is an entry: it goes through the
        // repeater, as an item without errors would have it.
        let item: Item = syn::parse_quote! { struct S<T: Base> { a: Local, t: T } };
        let tl = table_of(&item);
        let ix = lookup(&tl, syn::parse_quote!(Local)).unwrap();
        let mut copy = item.clone();
        let errors = read(&tl).resolve(&mut copy).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(s(&errors[0].syntax), "Base");
        assert_eq!(
            s(&copy),
            format!("structS<T:Base>{{a:{},t:T}}", call_of(&tl, ix))
        );
        let mut unchanged = item.clone();
        assert!(read(&tl).resolve_into(&mut unchanged).is_err());
        assert_eq!(s(&unchanged), s(&item));
        let item: Item = syn::parse_quote! { struct S { a: Local } };
        let tl = table_of(&item);
        let mut copy = item.clone();
        assert!(read(&tl).resolve(&mut copy).is_ok());
        assert_eq!(s(&copy), s(resolved(&tl, &item)));
        assert_ne!(s(&copy), s(&item));
    }
}
