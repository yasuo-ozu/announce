//! The table of an entry announced with `#[announce(repeater = ..)]`: the
//! `type_leak(..)` META.
//!
//! The definer analyses the item with [`type_leak`] and sends the resulting [`Referrer`] to the
//! consumer inside META. The consumer parses it back and rewrites the payload with it
//! ([`Referrer::visitor`]).
//!
//! [`TypeLeak`] is only the parsed META. It has no methods for the errors or for the
//! rewriting: a callback uses type-leak's API on its fields, or
//! [`Entry::item_resolved`](crate::format::Entry::item_resolved), which does it in one call.
//!
//! The errors of type-leak (the parts that no repeater can carry) are in the [`Referrer`] too, for
//! a definition with a `repeater`. The definer does not report them: the consumer does.
//! `Entry::item_resolved` visits the item, then reports the errors that the copy writes, all at
//! once. A callback that accepts some first uses [`Referrer::assume`] on [`TypeLeak::referrer`],
//! and ends with [`Referrer::finish`] after the visit. A callback that copies the parts of the
//! errors as written requires the module of the definition: [`TypeLeak::resolve`] visits the item
//! and returns the errors, and [`Entry::same_context_check`](crate::format::Entry::same_context_check)
//! checks the module for them. A definition without a `repeater` has no `type_leak(..)`
//! element: there, `#[announce]` reports these errors at the definition.
//!
//! The use-site arguments of a replacement come from [`Referrer::complete_args`], the
//! definer's impls from [`Referrer::repeater_impls`].

use proc_macro2::{Ident, Literal, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::visit_mut::VisitMut;
use syn::{Error, Item, Path, Result, Token};
use template_quote::quote;
use type_leak::{ContextId, Projection, Referrer};

/// Type table of an entry announced with `#[announce(repeater = ..)]`, from
/// [`Entry::type_leak`](crate::format::Entry::type_leak).
///
/// The payload is the original item. The definer numbered its relative types: the
/// *entries* `0, 1, ..` of the [`referrer`](Self::referrer), as type-leak defines them
/// ([`Referrer`]).
///
/// The entry `ix` resolves from any crate as a call of a macro of the repeater module, which
/// expands to `<HOST as REPEATER<ARGS, KEY>>::Type`, with the `KEY` and `ARGS` of [`Projection`].
/// announce gives the projection the `id` of the table, and the repeater module that the
/// definer named. [`Entry::item_resolved`](crate::format::Entry::item_resolved) rewrites an item
/// that way. The bodies of provided trait methods are not analysed, so nothing carries what they
/// name (see "What is not checked" in the docs of `announce::announce`).
///
/// The META element is
///
/// ```text
/// type_leak(repeater = $crate::__repeater, id = 42u64, context = 0, referrer = [ .. ])
/// ```
///
/// `referrer` is the `type_leak::Referrer` of the item in type-leak's own token format. It is
/// opaque to announce: do not parse it yourself. A version of type-leak with another
/// [format version](Referrer::FORMAT_VERSION) is an error that says by which `announce` the
/// definition was announced (the format of `announce` 0.2 is 14). `context` is the top-level
/// `ContextId` of the item in it, where a callback rewrites the item. The element is there for
/// every definition with `repeater = ..`, with errors in the `referrer` or without. A definition
/// without a `repeater` has no such element. Other keys are ignored when reading with
/// `syn::parse2::<TypeLeak>(meta)`.
///
/// A callback calls `Entry::item_resolved`. To decide on the errors first, it uses type-leak's
/// API on the field: [`assume`](Referrer::assume) with a rule, then the `visitor` (or
/// `complete_args` for a use site) on the item, and [`finish`](Referrer::finish) last. Dropping a
/// referrer that a visit has used, without `finish`, panics if the copy writes an error:
///
/// ```
/// # mod announce { pub use announce_core::*; pub use ::type_leak; }
/// use announce::format::TypeLeak;
/// use announce::type_leak::Projection;
/// use syn::visit_mut::VisitMut;
///
/// let meta: proc_macro2::TokenStream = {
///     let mut leaker = announce::type_leak::Leaker::new();
///     let item: syn::ItemStruct = syn::parse_quote! { struct S { a: Local } };
///     let context = leaker.intern_struct(&item);
///     let projection = Projection::new(syn::parse_quote!(crate::__repeater), 7);
///     TypeLeak::new(projection, context, leaker.into_referrer()).meta()
/// };
/// let tl: TypeLeak = syn::parse2(meta)?;
/// // Errors of type-leak would be accepted here: `tl.referrer.assume(rule)`.
/// let mut item: syn::Item = syn::parse_quote! { struct S { a: Local } };
/// tl.referrer.visitor(tl.context, &tl.projection).visit_item_mut(&mut item);
/// // The errors that the copy writes, after the visit.
/// tl.referrer.finish().unwrap();
/// let written = template_quote::ToTokens::to_token_stream(&item).to_string();
/// assert!(written.contains("crate :: __repeater_proj"));
/// # Ok::<(), syn::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct TypeLeak {
    /// How the definer wrote its impls, and so how the entries are written: the path of the
    /// repeater module (`$crate::__repeater`) and the `id` of the table, which is the `KEY`'s high
    /// half. It is the `repeater` and the `id` of the META, which a definition with a `repeater`
    /// always has.
    pub projection: Projection,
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
}

impl TypeLeak {
    /// The table of `referrer`, for the item whose top-level context is `context`, written by
    /// `projection`: the path of the repeater module and the `id` of the table
    /// ([`Projection::new`]).
    pub fn new(projection: Projection, context: ContextId, referrer: Referrer) -> Self {
        TypeLeak {
            projection,
            context,
            referrer,
        }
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
    /// #     let projection = type_leak::Projection::new(syn::parse_quote!(crate::__repeater), 7);
    /// #     TypeLeak::new(projection, context, leaker.into_referrer()).meta()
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
            .visitor(self.context, &self.projection)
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
        let (context, referrer) = (&self.context, &self.referrer);
        let (repeater, id) = (
            &self.projection.path,
            Literal::u64_suffixed(self.projection.id),
        );
        quote! {
            type_leak(repeater = #repeater, id = #id, context = #context, referrer = [#referrer])
        }
    }
}

impl Parse for TypeLeak {
    /// Reads the `type_leak(..)` META element ([`meta`](Self::meta)).
    fn parse(input: ParseStream) -> Result<Self> {
        let (mut repeater, mut id, mut context, mut referrer) = (None, None, None, None);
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
        // The path names the module without arguments (`Projection::new` panics otherwise).
        if let Some(repeater) = &repeater {
            let last = repeater.segments.last().map(|segment| &segment.arguments);
            if !matches!(last, Some(syn::PathArguments::None)) {
                return Err(Error::new_spanned(
                    repeater,
                    "announce: the `repeater` of the `type_leak(..)` META names the module \
                     without arguments",
                ));
            }
        }
        let projection =
            Projection::new(need(repeater, &name, "repeater")?, need(id, &name, "id")?);
        Ok(TypeLeak::new(projection, context, referrer))
    }
}

/// The format of type-leak that `announce` 0.2 writes in `referrer` (type-leak 0.8).
const FORMAT_OF_ANNOUNCE_0_2: u32 = 14;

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
    let by = if found == FORMAT_OF_ANNOUNCE_0_2 {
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
/// whether it knows the key; a key it does not know, with or without a value, is skipped, so a
/// later version can add keys. A value is skipped up to the next `,` that is outside groups and
/// outside `<..>` (so `Map<K, V>` is one value). A `<` that is never closed, as in `a < b`, ends
/// at the first `,` that starts the next element: `key =`.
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

/// Reads `key = value, ..` up to the end of `input`, as [`read_element`] does.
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

/// The value of `key`, or the error for a missing one.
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
    use syn::Type;
    use type_leak::{Assumption, EntryId, Leaker, Rules};

    fn s(ts: impl template_quote::ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    fn rules() -> Rules {
        Rules::new().crate_paths().primitive().external_crates()
    }

    fn projection() -> Projection {
        Projection::new(syn::parse_quote!(::my::__repeater), 7)
    }

    /// The table of `item` as announce makes it, with the repeater `::my::__repeater` and the id
    /// 7.
    fn table_of(item: &Item) -> TypeLeak {
        let mut leaker = Leaker::with_rule(rules());
        leaker.check_values = matches!(item, Item::Trait(_));
        let context = match item {
            Item::Struct(i) => leaker.intern_struct(i),
            Item::Enum(i) => leaker.intern_enum(i),
            Item::Trait(i) => leaker.intern_trait(i),
            _ => panic!("struct, enum or trait"),
        };
        TypeLeak::new(projection(), context, leaker.into_referrer())
    }

    /// The call of the macro of the repeater module that stands for the entry `ix` of `tl` where
    /// `Self` is `Self`, as type-leak writes it (`Projection::of`), without spaces.
    fn call_of(tl: &TypeLeak, ix: usize) -> String {
        let (entry, _, context) = tl
            .referrer
            .iter()
            .find(|(entry, ..)| entry.index() == ix)
            .unwrap();
        let this: Type = syn::parse_quote!(Self);
        s(tl.projection.of(&this, context, entry).unwrap())
    }

    /// The table that a callback reads from the META of `tl`: its own `Referrer`, with no visit
    /// recorded.
    fn read(tl: &TypeLeak) -> TypeLeak {
        syn::parse2(tl.meta()).unwrap()
    }

    /// `item` resolved by `tl` (`Entry::item_resolved` is this, for an entry).
    fn resolved(tl: &TypeLeak, item: &Item) -> Item {
        let mut item = item.clone();
        read(tl).resolve_into(&mut item).unwrap();
        item
    }

    /// The entries of `tl`.
    fn entries(tl: &TypeLeak) -> Vec<(EntryId, Type)> {
        (tl.referrer.iter())
            .map(|(entry, ty, _)| (entry, ty.clone()))
            .collect()
    }

    /// The entry of `tl` whose type is `ty`.
    fn lookup(tl: &TypeLeak, ty: Type) -> Option<usize> {
        entries(tl)
            .into_iter()
            .find(|(_, t)| *t == ty)
            .map(|(ix, _)| ix.index())
    }

    #[test]
    fn meta_round_trips() {
        let item: Item = syn::parse_quote! {
            pub trait Tr<'a, T: 'a + ::core::clone::Clone, const N: usize> {
                fn f<U>(&self, a: &'a Local<T>, b: Wrap<U>) -> Other<N>;
                fn g(&self) -> Local<u8>;
            }
        };
        let tl = table_of(&item);
        let back = read(&tl);
        // The indices are the definer's: an impl and a projection agree. The whole `Referrer`
        // reads back as written, with its errors.
        assert_eq!(back.referrer, tl.referrer);
        assert_eq!(back.context, tl.context);
        let projection = &back.projection;
        assert_eq!(s(&projection.path), "::my::__repeater");
        assert_eq!(projection.id, 7);
        assert!(entries(&back).len() >= 3);
        assert_eq!(entries(&back), entries(&tl));
        // The META has the repeater and the id, then the context and the referrer.
        let meta = s(tl.meta());
        assert!(
            meta.starts_with(&format!(
                "type_leak(repeater=::my::__repeater,id=7u64,context={},referrer=[\"type-leak-format-",
                tl.context
            )),
            "{}",
            meta
        );
    }

    #[test]
    fn the_errors_travel_in_the_referrer() {
        let item: Item = syn::parse_quote! {
            struct S<T: Base> { a: Local, b: Wrap<'_>, t: T }
        };
        let tl = table_of(&item);
        assert_eq!(tl.referrer.errors().len(), 2);
        let back = read(&tl);
        assert_eq!(back.referrer.errors(), tl.referrer.errors());
        assert_eq!(entries(&back).len(), 1);
        // The referrer is type-leak's own syntax: the entries, then `@ [ {error} .. ]`.
        let meta = s(tl.meta());
        assert!(meta.contains("@["), "{}", meta);
    }

    #[test]
    fn meta_ignores_unknown_keys_and_reports_an_old_format() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local } });
        let meta = tl.meta().to_string();
        let with_extra = meta.replace("id = 7u64", "id = 7u64, future = [1, 2], other");
        assert!(syn::parse_str::<TypeLeak>(&with_extra).is_ok());
        // An unknown value that is not a type ends at the `,` before the next key.
        let unclosed = meta.replace("id = 7u64", "cmp = a < b, id = 7u64");
        assert!(syn::parse_str::<TypeLeak>(&unclosed).is_ok());

        // The META of an announce before `generics` and `types` went, and the one that had the
        // `LeakerResult` of type-leak 0.9 as `result`.
        let old = "type_leak(repeater = ::my::R, id = 7u64, generics = [()], types = [Local])";
        let err = syn::parse_str::<TypeLeak>(old).unwrap_err();
        assert!(err.to_string().contains("older `announce`"), "{}", err);
        let old = meta.replace("referrer = [", "result = [");
        let err = syn::parse_str::<TypeLeak>(&old).unwrap_err();
        assert!(err.to_string().contains("older `announce`"), "{}", err);
    }

    #[test]
    fn an_old_meta_gets_an_error_that_names_what_is_missing_and_announce() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local } });
        let meta = format!(
            "type_leak(repeater = ::my::__repeater, id = 7u64, context = {}, referrer = [{}])",
            tl.context,
            s(&tl.referrer)
        );
        let err = |src: &str| syn::parse_str::<TypeLeak>(src).unwrap_err().to_string();
        // The error names the keys that are missing: one or both.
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

        // The META of announce 0.2.0 has all the keys, with the table in format 14 of type-leak.
        // Reading it is an error of announce, not the one of type-leak ("incompatible type-leak").
        let v02 = "type_leak(repeater = ::my::wire::Repeater, id = 42u64, context = 0, \
                   referrer = [\"type-leak-format-14\" (Meters)])";
        let message = err(v02);
        assert!(
            message.contains("announced by `announce` 0.2"),
            "{}",
            message
        );
        assert!(
            message.contains("the format 14 of type-leak"),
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
        // Another format, older or newer, is the output of another `announce`.
        let current = Referrer::FORMAT_VERSION;
        for other in [3, current - 1, current + 1] {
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
        // The tag of this version is read as before, and so are the other errors of the tag: a
        // missing tag and a tag that is none are the errors of type-leak.
        assert!(syn::parse_str::<TypeLeak>(&meta).is_ok());
        let message = err(&v02.replace("\"type-leak-format-14\"", "\"other\""));
        assert!(message.contains("an unrecognized tag"), "{}", message);
        let message = err(&v02.replace("\"type-leak-format-14\" ", ""));
        assert!(message.contains("no format tag"), "{}", message);
    }

    #[test]
    fn the_keys_and_the_name_of_the_element_are_checked() {
        let tl = table_of(&syn::parse_quote! { struct S { a: Local } });
        let (referrer, context) = (s(&tl.referrer), tl.context);
        let meta = |repeater: &str, id: &str, extra: &str| {
            format!(
                "type_leak({} {} context = {}, referrer = [{} {}])",
                repeater, id, context, referrer, extra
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
        // Without a context.
        let src = meta(r, i, "").replace(&format!("context = {},", context), "");
        assert!(err(src).contains("has no `context`: the definition was announced by an older"));
        // The repeater is a module without arguments.
        let src = meta("repeater = ::my::__repeater<u8>,", i, "");
        assert!(err(src).contains("without arguments"));
        // The context is one of the referrer's: another is an error at reading, not a panic where
        // the table is applied.
        let src = meta(r, i, "").replace(&format!("context = {},", context), "context = 9,");
        let message = err(src);
        assert!(message.contains("names the context 9"), "{}", message);
        assert!(message.contains("`referrer` does not have"), "{}", message);
    }

    #[test]
    fn entries_and_the_projection() {
        let tl = table_of(&syn::parse_quote! {
            struct S<T> { a: Local, b: Wrap<T>, c: u8 }
        });
        let local = lookup(&tl, syn::parse_quote!(Local)).unwrap();
        let wrap = lookup(&tl, syn::parse_quote!(Wrap<T>)).unwrap();
        assert_ne!(local, wrap);
        // The `KEY` has the id in its high half and the entry in its low half.
        let projection = &tl.projection;
        let entry = entries(&tl)[wrap].0;
        assert_eq!(projection.key(entry) >> 64, 7);
        assert_eq!(projection.key(entry) as u64 as usize, wrap);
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
        // The item is as it was.
        assert_eq!(s(&it), s(&item));
        let all: Vec<String> = err.into_iter().map(|e| e.to_string()).collect();
        assert_eq!(all.len(), 3, "{:?}", all);
        // The messages are type-leak's own.
        let own: Vec<String> = tl
            .referrer
            .errors()
            .iter()
            .map(|e| Error::from(e.clone()).to_string())
            .collect();
        assert_eq!(all, own);
        // Without a visit, `finish()` reports the same errors.
        assert_eq!(tl.referrer.finish().unwrap_err().len(), 3);
    }

    #[test]
    fn only_the_errors_that_the_copy_writes_are_reported() {
        // `LEN` is in the default of an associated const (`check_values`): an error of type-leak,
        // a relative path in a value. A copy that cuts the default does not write it.
        let item: Item = syn::parse_quote! {
            trait Tr { const N: usize = LEN; fn f(&self) -> Local; }
        };
        let tl = table_of(&item);
        assert_eq!(tl.referrer.errors().len(), 1);
        let cut: Item = syn::parse_quote! { trait Tr { const N: usize; fn f(&self) -> Local; } };
        let written = s(resolved(&tl, &cut));
        let ix = lookup(&tl, syn::parse_quote!(Local)).unwrap();
        assert!(written.contains(&call_of(&tl, ix)), "{}", written);
        // The whole item does write it.
        let err = read(&tl).resolve_into(&mut item.clone()).unwrap_err();
        assert_eq!(err.into_iter().count(), 1);
    }

    #[test]
    fn assume_decides_what_remains() {
        let item: Item = syn::parse_quote! {
            struct S<T: Base> { a: Local, b: Wrap<'_>, t: T }
        };
        let tl = table_of(&item);
        assert_eq!(tl.referrer.errors().len(), 2);
        // Vouch for `Base` by a rule: the part is copied as written.
        let rule = |assumption: &Assumption| assumption.starts_with(&syn::parse_quote!(Base));
        let mut one = read(&tl);
        one.referrer = one.referrer.assume(rule);
        assert_eq!(one.referrer.errors().len(), 1);
        assert_eq!(s(&one.referrer.errors()[0].syntax), "Wrap<'_>");
        assert!(one.resolve_into(&mut item.clone()).is_err());
        // Vouch for `Wrap` too: no error is left, and `Local` is still an entry (the rule does not
        // vouch for it), written through the repeater. The parts are as written.
        let rule = |assumption: &Assumption| {
            assumption.starts_with(&syn::parse_quote!(Base))
                || assumption.starts_with(&syn::parse_quote!(Wrap))
        };
        let mut none = read(&tl);
        none.referrer = none.referrer.assume(rule);
        assert!(none.referrer.errors().is_empty());
        let local = lookup(&none, syn::parse_quote!(Local)).unwrap();
        let out = s(resolved(&none, &item));
        assert!(
            out.contains(&format!("a:{}", call_of(&none, local))),
            "{}",
            out
        );
        assert!(
            out.contains("b:Wrap<'_>") && out.contains("T:Base"),
            "{}",
            out
        );
    }

    #[test]
    fn a_rule_that_vouches_for_everything_leaves_the_entries_as_written() {
        // `assume` removes the entries that need no `Self` and that the rule vouches for: the copy
        // writes them as written (a call in the module of the item does the same).
        let item: Item = syn::parse_quote! {
            struct S<T: Base> { a: Local, b: Wrap<'_>, t: T }
        };
        let mut all = read(&table_of(&item));
        all.referrer = all.referrer.assume(|_: &Assumption| true);
        assert!(all.referrer.errors().is_empty());
        assert!(entries(&all).is_empty());
        assert_eq!(s(resolved(&all, &item)), s(&item));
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
        // `resolve_into`, for `Entry::item_resolved`, leaves the item as it was on an error.
        let mut unchanged = item.clone();
        assert!(read(&tl).resolve_into(&mut unchanged).is_err());
        assert_eq!(s(&unchanged), s(&item));
        // Without errors both give the same item, and the result is `Ok`.
        let item: Item = syn::parse_quote! { struct S { a: Local } };
        let tl = table_of(&item);
        let mut copy = item.clone();
        assert!(read(&tl).resolve(&mut copy).is_ok());
        assert_eq!(s(&copy), s(resolved(&tl, &item)));
        assert_ne!(s(&copy), s(&item));
    }

    #[test]
    fn a_table_with_no_entry_leaves_the_item_as_it_is() {
        // Nothing to replace: the item is as written, with the projection.
        let item: Item = syn::parse_quote! { struct S { a: u8 } };
        let tl = table_of(&item);
        assert!(entries(&tl).is_empty());
        assert_eq!(s(resolved(&tl, &item)), s(&item));
    }

    #[test]
    fn a_const_of_a_type_that_is_no_primitive_is_an_error_of_type_leak() {
        // The Repeater carries a const by its primitive type only. The use of such a parameter is
        // no entry: it is an error of type-leak (`ConstWithoutSlot`), for the consumer to report.
        // So the table has nothing that the copy cannot write.
        let item: Item = syn::parse_quote! { struct S<const N: crate::Idx> { a: Wrap<N> } };
        let tl = table_of(&item);
        assert!(entries(&tl).is_empty());
        assert_eq!(tl.referrer.errors().len(), 1);
        assert_eq!(s(&tl.referrer.errors()[0].syntax), "Wrap<N>");
        assert_eq!(
            tl.referrer.errors()[0].reason,
            type_leak::Reason::ConstWithoutSlot
        );
        let err = read(&tl).resolve_into(&mut item.clone()).unwrap_err();
        assert_eq!(err.into_iter().count(), 1);
        // A relative type for the const is an error at the declaration too, and one for the
        // parameter itself.
        let item: Item = syn::parse_quote! { struct S<const N: Idx> { a: Wrap<N> } };
        let tl = table_of(&item);
        assert!(entries(&tl).is_empty());
        assert_eq!(tl.referrer.errors().len(), 3);
    }

    #[test]
    fn the_default_of_a_parameter_of_a_struct_is_written_without_self() {
        // `Self` is no good in the default of a generic parameter of a struct (E0735). The entry
        // there does not name `Self`, so the call of the macro has the host `()`, with no rewrite
        // after the visit.
        let item: Item = syn::parse_quote! { struct S<T = Local>(pub T, pub Local); };
        let tl = table_of(&item);
        let ix = lookup(&tl, syn::parse_quote!(Local)).unwrap();
        let out = s(resolved(&tl, &item));
        let call = call_of(&tl, ix);
        assert_eq!(
            out,
            format!("structS<T={call}>(pubT,pub{call});", call = call)
        );
        assert!(call.contains("()"), "{}", call);
        assert!(!out.contains("Self"), "{}", out);
        // A trait may write `Self` there, and its entry has the host `()` all the same.
        let item: Item = syn::parse_quote! { trait Tr<T = Local> { fn f(&self) -> T; } };
        let tl = table_of(&item);
        let ix = lookup(&tl, syn::parse_quote!(Local)).unwrap();
        let out = s(resolved(&tl, &item));
        assert!(
            out.starts_with(&format!("traitTr<T={}>", call_of(&tl, ix))),
            "{}",
            out
        );
        assert!(!out.contains("Self"), "{}", out.replace("&self", ""));
    }

    #[test]
    fn an_entry_that_names_self_is_written_with_self() {
        // The impl of such an entry is for what `Self` means: the item is rewritten like any other.
        // A struct that is not `pub` is for `Self`; a `pub` one for its own type (the host `()`).
        let item: Item = syn::parse_quote! { struct S { a: inner::G<Self> } };
        let tl = table_of(&item);
        let ix = lookup(&tl, syn::parse_quote!(inner::G<Self>)).unwrap();
        let (out, call) = (s(resolved(&tl, &item)), call_of(&tl, ix));
        assert_eq!(out, format!("structS{{a:{}}}", call));
        assert!(call.contains("Self"), "{}", call);
        let item: Item = syn::parse_quote! { pub struct S { a: inner::G<Self> } };
        let tl = table_of(&item);
        let ix = lookup(&tl, syn::parse_quote!(inner::G<Self>)).unwrap();
        let (out, call) = (s(resolved(&tl, &item)), call_of(&tl, ix));
        assert_eq!(out, format!("pubstructS{{a:{}}}", call));
        assert!(!call.contains("Self"), "{}", call);
        let item: Item = syn::parse_quote! {
            trait Tr { type A; fn f(&self) -> inner::G<Self::A>; }
        };
        let tl = table_of(&item);
        let ix = lookup(&tl, syn::parse_quote!(inner::G<Self::A>)).unwrap();
        let (out, call) = (s(resolved(&tl, &item)), call_of(&tl, ix));
        assert!(out.contains(&call), "{}", out);
        assert!(call.contains("Self"), "{}", call);
    }

    #[test]
    fn item_resolved_is_the_table_applied_to_the_payload() {
        use crate::format::{Entry, Input};
        let entry = |tl: &TypeLeak, item: &Item| -> Entry {
            let meta = tl.meta();
            let input: Input = syn::parse_quote! { [cb!] a::S! => [#meta] { #item } };
            input.entries[0].clone()
        };
        let item: Item = syn::parse_quote! { struct S<T> { a: Local, b: Wrap<T>, c: u8 } };
        let tl = table_of(&item);
        let out = entry(&tl, &item).item_resolved().unwrap();
        assert_eq!(s(&out), s(resolved(&tl, &item)));
        assert!(!s(&out).contains("a:Local"), "{}", s(&out));
        // The errors that remain are all reported at once, as one error each.
        let item: Item = syn::parse_quote! { struct S<T: Base> { a: Local, b: Wrap<'_>, t: T } };
        let tl = table_of(&item);
        let err = entry(&tl, &item).item_resolved().unwrap_err();
        assert_eq!(err.into_iter().count(), 2);
        // An empty table leaves the item as it is.
        let item: Item = syn::parse_quote! { struct S { a: u8 } };
        let tl = table_of(&item);
        assert_eq!(s(entry(&tl, &item).item_resolved().unwrap()), s(&item));
        // Without a `type_leak(..)` element there is no table: the item as written.
        let input: Input = syn::parse_quote! { [cb!] a::S! => [] { #item } };
        assert!(input.entries[0].type_leak().unwrap().is_none());
        assert_eq!(s(input.entries[0].item_resolved().unwrap()), s(&item));
    }
}
