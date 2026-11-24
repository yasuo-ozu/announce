//! Type context of a definition: `#[announce(repeater = path)]` and the
//! type-leak table.
//!
//! On the cfg-evaluated item, type-leak finds the types that would not resolve at a caller
//! (the *entries*), and the parts that no table can carry (the errors). How it does this is in
//! its own docs ([`type_leak::Leaker`], [`type_leak::Reason`]). announce decides:
//!
//! - The rules (`rules()`): `crate::` paths, every absolute path, primitives with
//!   `allow_primitive`, and with `allow_std_prelude = true` the prelude
//!   ([`type_leak::Rules::prelude`]). announce adds nothing to them.
//! - For a trait, `Leaker::check_values` is on, so the defaults of associated consts are read,
//!   but not the bodies of provided methods (`Leaker::check_bodies` stays off), as announce
//!   does not analyse them. Inline modules are not analysed.
//!
//! The result of the analysis is a [`Referrer`]: the entries, and the errors that remain. What
//! happens to the errors depends on the `repeater`:
//!
//! - With a `repeater` the definition carries them. They travel in the META inside the
//!   `Referrer`, and the consumer decides: it reports the ones that its copy writes
//!   (`Entry::item_resolved`), or accepts them (`Referrer::assume` on `TypeLeak::referrer`), or
//!   copies them as written and requires the call to be in the item's module
//!   (`Entry::same_context_check`). For the last, a table with errors comes with a private marker
//!   next to the item ([`Outcome::has_errors`]).
//! - Without a `repeater` nothing is carried. Every error of type-leak is an error at the
//!   definition, in type-leak's own words and at its own tokens. If the item also has types that
//!   need a repeater (the entries: relative types, which resolve in the item's module only), there
//!   is one error of announce's own at the name of the item that lists them. All of them are
//!   reported at once.
//!
//! announce also emits type-leak's check of the primitive names ([`Referrer::assertions`]): the
//! module of the definition must not shadow a primitive that a callback copies as written. It is
//! emitted at the definition whenever the item is analysed, with a table or without one:
//! [`Outcome::assertions`].
//!
//! announce has two errors of its own at the definition: an item without a `repeater` that has types
//! that need one (a type alias takes none), and a `mock` with a `repeater` that has a type that
//! names `Self` ([`mock_self_error`]): the impl of that entry names the item, which a mock does not
//! emit. The others are type-leak's, in its own words and at its own tokens. They are the errors of
//! the `Referrer` without a `repeater`. With one, every error of type-leak is carried, a const
//! generic of a type that is not a primitive too ([`type_leak::Reason::ConstWithoutSlot`]): none is
//! an error at the definition.
//!
//! The repeater is the module that `define_repeater!` defines in the definer's crate
//! ([`type_leak::repeater_definition`]): 17 traits and the macro `NAME_proj!` at the root of the
//! crate, with `NAME` the name of the module. Each entry `I` of the `Referrer` gets an impl of one
//! of the traits, written by type-leak ([`Referrer::repeater_impls`]): for `()` if the entry needs
//! no `Self`. If it names `Self`: for `()` with the item's type written for `Self` for a `pub`
//! struct, enum or union, for the item itself for another one, and for `__S` with the trait as its
//! bound for a trait:
//!
//! ```text
//! impl<P..> REPEATER::Repeater9<(ARGS..), KEY> for () { type Type = T_I; }
//! impl<P..> REPEATER::Repeater9<(ARGS..), KEY> for ITEM<P..> { type Type = T_I; }  // names Self
//! impl<P.., __S: ?Sized + TRAIT> REPEATER::Repeater9<(ARGS..), KEY> for __S { .. } // names Self
//! ```
//!
//! `KEY` and `ARGS` are those of [`type_leak::Projection`]; announce gives it the `id` of the
//! table. Each impl has `#[allow(deprecated, unknown_lints, non_local_definitions)]`: it names the
//! item and the types that it carries, which may be `#[deprecated]`, and the author wrote no use of
//! them there; and where the item is in a function body, the trait and the self type of the impl
//! are not the item's, which is a `non_local_definitions` of rustc (an anonymous `const _` around
//! the impls does not help: rustc takes what is in it as written where the `const` is). The
//! payload stays the original item. The META of the entry is
//!
//! ```text
//! type_leak(repeater = .., id = .., context = .., referrer = [..])
//! ```
//!
//! `referrer` is the `Referrer` as type-leak serializes it. The element is there for every
//! definition with a `repeater`, with errors or without, and with an empty `Referrer` where there
//! is no entry. A definition without a `repeater` has no `type_leak(..)` element: there is no impl
//! behind it, and an error of type-leak is an error at the definition. A callback rewrites the
//! payload with it (`announce::format::Entry::item_resolved`).

use crate::format::TypeLeak;
use crate::options::Options;
use proc_macro2::{Span, TokenStream};
use syn::{Item, ItemImpl, Path, Result, Type};
use template_quote::ToTokens;
use type_leak::{ContextId, Projection, Referrer, Rules, SelfRequirement};

/// What [`table`] makes of an item: the table, and the check that goes with the definition.
#[derive(Default)]
pub(crate) struct Outcome {
    /// Impls emitted at the definition site. Empty for an item without a table.
    pub(crate) impls: TokenStream,
    /// `type_leak(repeater = .., id = .., context = .., referrer = [..])`: the META of an item with
    /// a `repeater` (also where it has no entry and no error: the table is empty). Empty for an
    /// item without one: nothing is carried there, and what a table would have to carry is an
    /// error.
    pub(crate) meta: TokenStream,
    /// Whether the `referrer` has errors of type-leak: the parts that a callback copies as written,
    /// which resolve in the item's module only. The definition gets the marker that
    /// `Entry::same_context_check` looks for (`generate::here_marker`, keyed by the `id` of the
    /// table). `false` for an item without a table.
    pub(crate) has_errors: bool,
    /// type-leak's check of the primitive names (`Referrer::assertions()`). Empty where a callback
    /// copies none as written. It belongs to the definition whether the item has a table or not.
    pub(crate) assertions: TokenStream,
}

/// The repeater must be a module of this crate (`crate::..` / `$crate::..`), defined by
/// `define_repeater!`: the table implements its traits for `()` or for a type parameter, which the
/// orphan rule only allows for a local trait. Callers reach it through `$crate`. So the path
/// starts with `crate` or `$crate` (no leading `::`), has the module's name after that, and has no
/// arguments.
pub(crate) fn check_repeater(repeater: &Path) -> Result<()> {
    if is_module_path(repeater) {
        Ok(())
    } else {
        Err(syn::Error::new_spanned(
            repeater,
            "`repeater` must be a module of this crate defined by define_repeater!, written \
             `crate::path::to::__repeater` (callers resolve it through `$crate`, and the table \
             implements its traits for `()` or a type parameter, which the orphan rule only \
             allows for a local trait)",
        ))
    }
}

/// Whether `path` can name the repeater module of this crate: `crate::..` or `$crate::..` with at
/// least one name after that, no leading `::` and no arguments.
pub(crate) fn is_module_path(path: &Path) -> bool {
    let first = path.segments.first().map(|s| s.ident.to_string());
    let local =
        path.leading_colon.is_none() && matches!(first.as_deref(), Some("crate" | "$crate"));
    let bare = path
        .segments
        .iter()
        .all(|segment| segment.arguments.is_none());
    local && bare && path.segments.len() >= 2
}

/// Token streams print a space between every token (`inner :: G < Self :: A >`,
/// `T : :: core :: convert :: From < G < T > >`); text with such types in it
/// printed as one writes them.
fn tidy(text: &str) -> String {
    // `T : :: core` must not become `T :::core`.
    const LEADING: &str = "\u{1}";
    let mut text = text.replace(" : :: ", &format!(": {}", LEADING));
    for (from, to) in [
        (" :: ", "::"),
        (":: ", "::"),
        (" ::", "::"),
        (" <", "<"),
        ("< ", "<"),
        (" >", ">"),
        ("& ", "&"),
        (" ,", ","),
        (" : ", ": "),
        (" ! ", "!"),
        ("! (", "!("),
        ("! [", "!["),
        ("! {", "!{"),
        (",>", ">"),
    ] {
        text = text.replace(from, to);
    }
    text.replace(LEADING, "::")
}

/// The rules of type-leak for `opts`: what a copy may write as written. `crate::` paths, and
/// every absolute path (the same crate on both sides); primitives with `allow_primitive`; the
/// prelude with `allow_std_prelude`. Nothing else.
fn rules(opts: &Options) -> Rules {
    let mut rules = Rules::new().crate_paths().external_crates();
    if opts.allow_primitive {
        rules = rules.primitive();
    }
    if opts.allow_std_prelude {
        rules = rules.prelude();
    }
    rules
}

/// Runs type-leak over `item`, which [`table`] has found to be analysed (a struct, an enum, a
/// union, a trait or a type alias). It gives what type-leak found (the entries and the errors,
/// which stay in the `Referrer`: they are the consumer's to report), and the top-level context of
/// the item in it.
fn intern(item: &Item, opts: &Options) -> (Referrer, ContextId) {
    let mut leaker = type_leak::Leaker::with_rule(rules(opts));
    // The default values of associated consts, but not the bodies of provided methods: a
    // relative path in a body is not an error for announce (`check_bodies` stays off).
    leaker.check_values = matches!(item, Item::Trait(_));
    let context = match item {
        Item::Struct(s) => leaker.intern_struct(s),
        Item::Enum(e) => leaker.intern_enum(e),
        Item::Union(u) => leaker.intern_union(u),
        Item::Trait(t) => leaker.intern_trait(t),
        Item::Type(a) => {
            leaker
                .enter_generics(&a.generics, |view| syn::visit::visit_item_type(view, a))
                .0
        }
        _ => unreachable!("`table` passes the analysed items only"),
    };
    // The same type text is one entry per context (method generics with different bounds, a
    // generic named like a type): each has its own impl and its own arguments. The Referrer is of
    // what type-leak could intern, whatever it refused.
    (leaker.into_referrer(), context)
}

/// The types of the item that need a `repeater`, as the definer wrote them (the entries of the
/// `Referrer`, each once, in order), if it has any; `None` if it has none: an entry exists for
/// each type that gets an impl of a repeater.
fn types_needing_repeater(referrer: &Referrer) -> Option<Vec<String>> {
    if referrer.is_empty() {
        return None;
    }
    let mut names = Vec::<String>::new();
    for (_, ty, _) in referrer.iter() {
        let name = as_written(ty);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Some(names)
}

/// The tokens of `ty` as the definer reads them.
fn as_written(ty: &Type) -> String {
    tidy(&ty.to_token_stream().to_string()).replace("$crate", "crate")
}

/// The errors of a mock with a `repeater`, one at each type (once for the same text) that needs
/// what `Self` means, in the order of the entries; `None` if there is none.
///
/// A mock is not emitted, so what the impl of such an entry names does not exist at the
/// definition: the impl is for the item itself (a struct, enum or union that is not `pub`, a
/// trait: for any implementor of it, with the trait as the bound), or it writes the item's type
/// for `Self` (a `pub` struct, enum or union: for `()`). The entries that need no `Self` have
/// their impls for `()`, which are fine. So does an entry that needs `Self` of an item that is
/// nested in the analysed code ([`SelfRequirement::Any`]): its impl is for a parameter that has
/// the bounds of the nested item, and names none of this item.
fn mock_self_error(referrer: &Referrer) -> Option<syn::Error> {
    let mut seen = Vec::<String>::new();
    let mut error: Option<syn::Error> = None;
    for (_, ty, context) in referrer.iter() {
        let names_item = matches!(&context.self_ty, Some(r) if !matches!(r, SelfRequirement::Any));
        let name = as_written(ty);
        if !names_item || seen.contains(&name) {
            continue;
        }
        let new = syn::Error::new_spanned(
            ty,
            format!(
                "a `mock` with a `repeater` cannot carry a type that names `Self`, because the \
                 mock is not emitted: write this type with an absolute path: `{}`",
                name
            ),
        );
        seen.push(name);
        match &mut error {
            Some(error) => error.combine(new),
            None => error = Some(new),
        }
    }
    error
}

/// The one error of announce at an item without a `repeater` that has types that need one, at the
/// name of the item: what the definer can do, and the types.
fn needs_repeater_error(item: &Item, names: &[String]) -> Result<syn::Error> {
    let (ident, _) = crate::generate::ident_vis(item)?;
    let fix = if matches!(item, Item::Type(_)) {
        "a type alias takes no `repeater`: write these types with absolute paths"
    } else {
        "add `repeater = ..` to the `#[announce]`, or write these types with absolute paths"
    };
    let message = if names.is_empty() {
        fix.to_string()
    } else {
        let list: Vec<String> = names.iter().map(|n| format!("`{}`", n)).collect();
        format!("{}: {}", fix, list.join(", "))
    };
    Ok(syn::Error::new_spanned(ident, message))
}

/// Enforces `repeater` when it is needed, and builds the table, or reports why there is none. The
/// check of type-leak that the primitive names are not shadowed (`Referrer::assertions()`) belongs
/// to the definition, so it is in the outcome for every item that is analysed, with a table or
/// without one.
///
/// With a `repeater` the table has the impls and the META, with the errors of type-leak in it for
/// the consumer. The impls come first (`Referrer::repeater_impls`); none can fail, and no error of
/// type-leak is an error at the definition. A `mock` is an error if an entry needs `Self`
/// ([`mock_self_error`]), as the mock is not emitted.
///
/// Without a `repeater` nothing is carried, so the item has no table: the errors of type-leak
/// (`Referrer::finish`, with no visit: all of them) are errors at the definition, in its own words
/// and at its own tokens. If the item has types that need a repeater (they would get an impl,
/// [`types_needing_repeater`]) there is one more, announce's own, at the name of the item: it
/// lists the types. Both are reported at once, announce's first.
pub(crate) fn table(item: &Item, opts: &crate::options::Options, random: u64) -> Result<Outcome> {
    let repeater = opts.repeater.as_ref();
    // The path was checked when the options were parsed. `Options` can be built by hand too
    // (`announce::machinery`), and type-leak panics for a path with arguments.
    if let Some(repeater) = repeater {
        check_repeater(repeater)?;
    }
    // Type aliases are not a type-leak target: their right-hand side must be
    // written with paths that resolve everywhere.
    if let (Item::Type(_), Some(a)) = (item, repeater) {
        return Err(syn::Error::new_spanned(
            a,
            "`repeater` is not supported on type aliases; write the right-hand side with absolute paths",
        ));
    }
    // Inline modules are not analysed (the documented wrapper pattern), nor is anything else that
    // is no type definition.
    if !matches!(
        item,
        Item::Struct(_) | Item::Enum(_) | Item::Union(_) | Item::Trait(_) | Item::Type(_)
    ) {
        return match repeater {
            Some(a) => Err(syn::Error::new_spanned(
                a,
                "`repeater` is supported on struct, enum, union and trait items",
            )),
            None => Ok(Outcome::default()),
        };
    }
    let (referrer, context) = intern(item, opts);
    let assertions = referrer.assertions();
    let projection = match repeater {
        Some(repeater) => Projection::new(repeater.clone(), random),
        None => {
            let own = types_needing_repeater(&referrer)
                .map(|names| needs_repeater_error(item, &names))
                .transpose()?;
            // No visitor was made: `finish()` reports every error.
            let leak = referrer.finish().err().map(syn::Error::from);
            return match (own, leak) {
                (None, None) => Ok(Outcome {
                    assertions,
                    ..Outcome::default()
                }),
                (Some(mut error), Some(leak)) => {
                    error.combine(leak);
                    Err(error)
                }
                (Some(error), None) | (None, Some(error)) => Err(error),
            };
        }
    };
    // A mock is not emitted: an impl that names the item (or writes its type for `Self`) would
    // not compile, and no copy could reach the type.
    if opts.mock.is_some() {
        if let Some(error) = mock_self_error(&referrer) {
            return Err(error);
        }
    }
    let mut impls = TokenStream::new();
    for r in referrer.repeater_impls(&projection) {
        let mut imp: ItemImpl = r.into();
        imp.attrs.push(syn::parse_quote!(#[doc(hidden)]));
        // The impl names the item (for `Self`) and the types that it carries, which may be
        // deprecated: it is no use of them that the author wrote. In a function body the trait
        // and the self type (`()`, or a type parameter) are not the item's, so rustc's
        // `non_local_definitions` would warn, and a crate that denies warnings would not build. It
        // is the same in an anonymous `const _` (rustc takes its items as written where the
        // `const` is), so the impls are not wrapped. `unknown_lints` is in the list for a
        // toolchain that does not know the lint (before 1.79), which would warn.
        imp.attrs.push(syn::parse_quote!(
            #[allow(deprecated, unknown_lints, non_local_definitions)]
        ));
        imp.to_tokens(&mut impls);
    }
    let has_errors = !referrer.errors().is_empty();
    let table = TypeLeak::new(projection, context, referrer);
    // The consumer reads the META back and uses the same indices as the impls
    // above, so the table must survive its own serialization unchanged.
    let meta = table.meta();
    // A self-check of the serialization: it re-parses the META it just wrote, so it runs in
    // debug builds and tests only.
    if cfg!(debug_assertions) {
        check_round_trip(&meta, &table)?;
    }
    Ok(Outcome {
        impls,
        meta,
        has_errors,
        assertions,
    })
}

/// The table that a consumer parses from `meta` is the one the impls were
/// written from (same entries, same indices, same contexts, same errors).
fn check_round_trip(meta: &TokenStream, table: &TypeLeak) -> Result<()> {
    let read: TypeLeak = syn::parse2(meta.clone())?;
    let same = |a: &Projection, b: &Projection| {
        a.id == b.id && a.path.to_token_stream().to_string() == b.path.to_token_stream().to_string()
    };
    if same(&read.projection, &table.projection)
        && read.context == table.context
        && read.referrer == table.referrer
    {
        Ok(())
    } else {
        Err(syn::Error::new(
            Span::call_site(),
            "announce: internal error: the type-leak table does not read back as written",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::TypeLeak;
    use crate::options::Options;
    use syn::Type;
    use template_quote::quote;
    use type_leak::Assumption;

    fn item(ts: TokenStream) -> Item {
        syn::parse2(ts).unwrap()
    }

    fn opts() -> Options {
        Options::default()
    }

    fn with_repeater() -> Options {
        Options {
            repeater: Some(syn::parse_quote!(crate::__repeater)),
            ..Options::default()
        }
    }

    fn mock_with_repeater() -> Options {
        Options {
            mock: Some(syn::parse_quote!(::core::option::Option)),
            ..with_repeater()
        }
    }

    fn prelude() -> Options {
        Options {
            allow_std_prelude: true,
            ..Options::default()
        }
    }

    fn squash(ts: impl ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    /// The entries that type-leak finds in `it`, as text.
    fn analysed(it: TokenStream, o: &Options) -> Vec<String> {
        let (referrer, _) = intern(&item(it), o);
        referrer.iter().map(|(_, t, _)| squash(t)).collect()
    }

    /// The errors that type-leak finds in `it`: the text of the syntax of each.
    fn errors_of(it: TokenStream, o: &Options) -> Vec<String> {
        let (referrer, _) = intern(&item(it), o);
        (referrer.errors().iter())
            .map(|e| squash(&e.syntax))
            .collect()
    }

    /// Whether type-leak finds nothing in `it`: no entry and no error.
    fn clean(it: TokenStream, o: &Options) -> bool {
        let (referrer, _) = intern(&item(it), o);
        referrer.is_empty() && referrer.errors().is_empty()
    }

    /// The types of `it` that need a repeater, as text; `None` if it has none.
    fn needing(it: TokenStream) -> Option<Vec<String>> {
        let (referrer, _) = intern(&item(it), &opts());
        types_needing_repeater(&referrer)
    }

    /// `ty` is the one relative type of `it`: a type that needs a repeater without one, an entry
    /// and an impl with one.
    fn carried(it: TokenStream, ty: &str) {
        assert_eq!(needing(it.clone()), Some(vec![ty.to_string()]), "{}", it);
        assert_eq!(analysed(it.clone(), &with_repeater()), [ty], "{}", it);
        let impls = squash(&tabled(it.clone()).impls);
        assert!(
            impls.contains(&format!("typeType={};", ty)),
            "{}: {}",
            it,
            impls
        );
    }

    /// The errors that `table` reports at the definition of `it`, a text each.
    fn errors_of_definition(it: TokenStream, o: &Options) -> Vec<String> {
        let e = table(&item(it), o, 99).err().expect("an error");
        e.into_iter().map(|e| e.to_string()).collect()
    }

    /// The table of `it` with the repeater `crate::__repeater` and the id 42.
    fn tabled(it: TokenStream) -> Outcome {
        let outcome = table(&item(it), &with_repeater(), 42).unwrap();
        assert!(!outcome.meta.is_empty(), "a table");
        outcome
    }

    /// Whether `it` gets no table (with the id 1): no impl, no META and no marker.
    fn no_table(it: &Item, o: &Options) -> bool {
        let outcome = table(it, o, 1).unwrap();
        outcome.impls.is_empty() && outcome.meta.is_empty() && !outcome.has_errors
    }

    /// The `KEY` argument of the repeater for the entry `nth` of [`tabled`], as `squash` prints it.
    fn key(nth: usize) -> String {
        let projection = Projection::new(syn::parse_quote!(crate::__repeater), 42);
        let entry: type_leak::EntryId = syn::parse_str(&nth.to_string()).unwrap();
        format!("{}u128", projection.key(entry))
    }

    /// The entries of `table`.
    fn entries(table: &TypeLeak) -> Vec<(type_leak::EntryId, Type)> {
        (table.referrer.iter())
            .map(|(entry, ty, _)| (entry, ty.clone()))
            .collect()
    }

    /// The META of `it`, read back; `None` where it has no META, which is for every item
    /// without a repeater (`table` is an error or empty there).
    fn meta_of(it: TokenStream, o: &Options) -> Option<TypeLeak> {
        let meta = table(&item(it), o, 42).unwrap().meta;
        if meta.is_empty() {
            return None;
        }
        Some(syn::parse2(meta).unwrap())
    }

    #[test]
    fn tidy_prints_types_as_written() {
        assert_eq!(tidy("'inner :: G < Self :: A >'"), "'inner::G<Self::A>'");
        assert_eq!(tidy("Box < Wrap < '_ > >"), "Box<Wrap<'_>>");
        assert_eq!(tidy("Vec < & 'a u8 >"), "Vec<&'a u8>");
        assert_eq!(tidy("(A , B)"), "(A, B)");
        assert_eq!(
            tidy("T : :: core :: convert :: From < inner :: G < T > >"),
            "T: ::core::convert::From<inner::G<T>>"
        );
        assert_eq!(tidy("const N : inner :: Ty"), "const N: inner::Ty");
        // Tokens print differently inside the compiler and outside of it.
        assert_eq!(tidy("two ! ()"), "two!()");
        assert_eq!(tidy("two! ()"), "two!()");
        assert_eq!(tidy("vec! [1 , 2]"), "vec![1, 2]");
        // Prose and text that is tidy already stay as they are.
        let prose = "write `<Self as Tr>::A`, or use `crate::X` (e.g. `&'a self`)";
        assert_eq!(tidy(prose), prose);
    }

    #[test]
    fn check_repeater_accepts_modules_of_this_crate_only() {
        for ok in ["crate::__repeater", "crate::m::__repeater"] {
            let p: Path = syn::parse_str(ok).unwrap();
            assert!(check_repeater(&p).is_ok(), "{}", ok);
        }
        for bad in [
            "::other::__repeater",
            "__repeater",
            "other::__repeater",
            "self::__repeater",
            "super::__repeater",
            "::crate::__repeater",
            "::__repeater",
            // The module has a name: `crate` alone is no module to define.
            "crate",
            // No arguments, on any segment.
            "crate::__repeater<u8>",
            "crate::m<u8>::__repeater",
        ] {
            let p: Path = syn::parse_str(bad).unwrap();
            let e = check_repeater(&p).unwrap_err().to_string();
            assert!(
                e.contains("`repeater` must be a module of this crate defined by define_repeater!"),
                "{}: {}",
                bad,
                e
            );
        }
    }

    #[test]
    fn a_repeater_set_by_hand_is_checked_too() {
        // `Options` has a public field: no panic of type-leak for a path that parsing refuses.
        let it = item(quote! { pub struct S { pub a: Local } });
        for bad in ["crate::__repeater<u8>", "__repeater", "::other::__repeater"] {
            let o = Options {
                repeater: Some(syn::parse_str(bad).unwrap()),
                ..Options::default()
            };
            let e = table(&it, &o, 1).err().unwrap().to_string();
            assert!(
                e.contains("must be a module of this crate"),
                "{}: {}",
                bad,
                e
            );
        }
    }

    #[test]
    fn options_parse_runs_check_repeater() {
        let o: Options = syn::parse_quote!(repeater = crate::__repeater);
        assert!(o.repeater.is_some());
        let e = syn::parse2::<Options>(quote! { repeater = ::other::__repeater })
            .err()
            .unwrap();
        assert!(
            e.to_string().contains("must be a module of this crate"),
            "{}",
            e
        );
    }

    #[test]
    fn a_type_alias_with_a_relative_type_has_an_error_that_lists_it() {
        // A type alias takes no `repeater`: its own text, at the name of the alias.
        let text = |ty: &str| {
            format!(
                "a type alias takes no `repeater`: write these types with absolute paths: `{}`",
                ty
            )
        };
        assert_eq!(
            errors_of_definition(quote! { type A = Local; }, &opts()),
            [text("Local")]
        );
        assert_eq!(
            errors_of_definition(quote! { type B<T> = Wrap<T>; }, &opts()),
            [text("Wrap<T>")]
        );
        // A prelude name is relative too.
        assert_eq!(
            errors_of_definition(quote! { type C = Vec<u8>; }, &opts()),
            [text("Vec<u8>")]
        );
        // Every type once, in one error.
        assert_eq!(
            errors_of_definition(
                quote! { type D = Wrap<Local, Self, Other, Local>; },
                &opts()
            )[0],
            text("Local`, `Other")
        );
    }

    #[test]
    fn repeater_on_a_type_alias_is_an_error() {
        let e = table(&item(quote! { type A = crate::X; }), &with_repeater(), 1)
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.contains("`repeater` is not supported on type aliases"),
            "{}",
            e
        );
        // Before any analysis: also with a relative right-hand side.
        let e = table(&item(quote! { type A = Local; }), &with_repeater(), 1)
            .err()
            .unwrap()
            .to_string();
        assert!(
            e.contains("`repeater` is not supported on type aliases"),
            "{}",
            e
        );
    }

    #[test]
    fn modules_and_functions_are_not_analysed() {
        let m = item(quote! { mod m { pub struct S { a: Local } } });
        // Nothing of the module is analysed: no table, and no check of the primitive names.
        let none = table(&m, &opts(), 1).unwrap();
        assert!(none.impls.is_empty() && none.meta.is_empty() && !none.has_errors);
        assert!(none.assertions.is_empty());
        let e = table(&m, &with_repeater(), 1).err().unwrap().to_string();
        assert!(
            e.contains("`repeater` is supported on struct, enum, union and trait items"),
            "{}",
            e
        );
        let f = item(quote! { fn f(a: Local) {} });
        let none = table(&f, &opts(), 1).unwrap();
        assert!(none.impls.is_empty() && none.meta.is_empty() && !none.has_errors);
        assert!(none.assertions.is_empty());
        assert!(table(&f, &with_repeater(), 1).is_err());
    }

    #[test]
    fn intern_lists_the_relative_types() {
        let o = opts();
        // Enums, unions and traits are analysed too.
        assert_eq!(analysed(quote! { enum E { A(Local), B } }, &o), ["Local"]);
        assert_eq!(analysed(quote! { union U { a: Local } }, &o), ["Local"]);
        assert_eq!(
            analysed(quote! { trait T { fn f(&self) -> Local; } }, &o),
            ["Local"]
        );
    }

    #[test]
    fn a_type_of_another_crate_is_no_entry() {
        // Every absolute path is the same crate on both sides: `::std` as well as `::other`.
        let o = opts();
        assert!(clean(
            quote! { struct S { a: ::other::X<u8>, b: ::std::vec::Vec<crate::Y> } },
            &o
        ));
    }

    #[test]
    fn intern_honours_the_primitive_and_prelude_options() {
        let it = quote! { struct S { a: u8, b: Vec<u8> } };
        let no_primitive = Options {
            allow_primitive: false,
            ..Options::default()
        };
        assert!(analysed(it.clone(), &no_primitive)
            .iter()
            .any(|t| t == "u8"));
        let default = analysed(it.clone(), &opts());
        assert_eq!(default, ["Vec<u8>"]);
        assert!(analysed(it, &prelude()).is_empty());
    }

    #[test]
    fn types_in_associated_const_defaults_are_carried() {
        // type-leak reads the default of an associated const (`check_values`), so the type
        // in it is an entry like any other.
        let it = quote! { trait Tr { const N: usize = ::core::mem::size_of::<inner::Local>(); } };
        carried(it, "inner::Local");
        // A relative path that is not a type is an error of type-leak, for the consumer: it is
        // not a cause here.
        let it = quote! { trait Tr { const N: usize = LEN; fn f(&self) -> Local; } };
        assert_eq!(needing(it), Some(vec!["Local".to_string()]));
    }

    #[test]
    fn the_bodies_of_provided_methods_are_not_analysed() {
        // `check_values` is on for a trait, but `check_bodies` is off.
        let it = quote! {
            trait Tr {
                const N: usize = 4;
                fn f(&self) { helper(); let x: Local = Local; }
                fn g(&self) -> u8 { Self::N as u8 }
            }
        };
        assert!(clean(it.clone(), &opts()));
        assert!(analysed(it, &with_repeater()).is_empty());
        // The signature is read all the same.
        let it = quote! { trait Tr { fn f(&self, a: Local) { helper(); } } };
        carried(it, "Local");
    }

    #[test]
    fn relative_types_without_repeater_are_one_error_at_the_name_of_the_item() {
        let fix = "add `repeater = ..` to the `#[announce]`, or write these types with absolute \
                   paths";
        // One error that names the type, as the definer wrote it.
        for (it, ty) in [
            (quote! { pub struct S { pub a: Local } }, "Local"),
            // Tokens print with a space between them here (not in a proc macro).
            (quote! { pub struct S { pub a: [u8; N] } }, "[u8 ; N]"),
            (quote! { pub enum S { A(Local), B } }, "Local"),
            (quote! { pub union S { pub a: Local } }, "Local"),
            (quote! { pub trait S { fn f(&self) -> Local; } }, "Local"),
        ] {
            assert_eq!(
                errors_of_definition(it.clone(), &opts()),
                [format!("{}: `{}`", fix, ty)],
                "{}",
                it
            );
        }
        // Every type that needs a repeater, once each and in order, in the one error.
        let it = quote! { struct S { a: Local, b: Other, c: Local, d: u8 } };
        assert_eq!(
            errors_of_definition(it, &opts()),
            [format!("{}: `Local`, `Other`", fix)]
        );
        // Should the list be empty, the sentence stands alone.
        let e = needs_repeater_error(&item(quote! { struct S; }), &[]).unwrap();
        assert_eq!(e.to_string(), fix);
        let e = needs_repeater_error(&item(quote! { type A = u8; }), &[]).unwrap();
        assert_eq!(
            e.to_string(),
            "a type alias takes no `repeater`: write these types with absolute paths"
        );
    }

    #[test]
    fn a_type_that_is_an_entry_of_two_contexts_is_listed_once() {
        // The same text is an entry of each context (the generics of the methods differ), and one
        // name in the error.
        let it = quote! {
            trait Tr {
                fn f<T: ::core::fmt::Debug>(&self, a: Wrap<T>);
                fn g<T: ::core::fmt::Display>(&self, a: Wrap<T>);
            }
        };
        assert_eq!(analysed(it.clone(), &opts()), ["Wrap<T>", "Wrap<T>"]);
        assert_eq!(needing(it), Some(vec!["Wrap<T>".to_string()]));
    }

    #[test]
    fn a_type_that_needs_self_needs_a_repeater_too() {
        // A type that names `Self` is relative like any other.
        assert_eq!(
            needing(quote! { struct S { a: inner::G<Self>, b: Other<Self> } }),
            Some(vec![
                "Other<Self>".to_string(),
                "inner::G<Self>".to_string()
            ])
        );
        assert_eq!(
            needing(quote! { trait Tr { type A; fn f(&self) -> inner::G<Self::A>; } }),
            Some(vec!["inner::G<Self::A>".to_string()])
        );
        // A const generic of a type that is no primitive: the type is no entry (an error of
        // type-leak instead, `ConstWithoutSlot`), so no repeater could carry it.
        assert_eq!(
            needing(quote! { struct S<const N: crate::Idx> { a: Wrap<N> } }),
            None
        );
    }

    #[test]
    fn nothing_to_carry_gives_no_table_without_repeater() {
        let it = item(quote! { struct S { a: u8, b: crate::X, c: ::std::string::String } });
        assert!(no_table(&it, &opts()));
    }

    #[test]
    fn repeater_table_has_one_impl_per_type() {
        let outcome = tabled(quote! { struct S { a: Local, b: Other, c: Local } });
        let impls = squash(&outcome.impls);
        // The entries need no `Self`: the impls are for `()`, in a trait of the repeater module.
        assert_eq!(impls.matches("for()").count(), 2, "{}", impls);
        assert_eq!(
            impls.matches("crate::__repeater::Repeater").count(),
            2,
            "{}",
            impls
        );
        // The arguments come first: `Repeater<ARGS, KEY>`.
        for nth in 0..2 {
            let path = format!("<(),{}>for()", key(nth));
            assert!(impls.contains(&path), "{}", impls);
        }
        assert!(
            impls.contains("typeType=Local;") && impls.contains("typeType=Other;"),
            "{}",
            impls
        );
        let meta = squash(&outcome.meta);
        assert!(
            meta.starts_with(
                "type_leak(repeater=crate::__repeater,id=42u64,context=1,referrer=[\"type-leak-format-"
            ),
            "{}",
            meta
        );
    }

    #[test]
    fn a_const_generic_of_a_type_that_is_no_primitive_is_an_error_of_type_leak() {
        // The repeater carries a const by its primitive type only. A type that uses such a
        // parameter is no entry: type-leak has an error for it (`ConstWithoutSlot`), at the type
        // and in its own words. With a repeater it is carried, with the others; the definition
        // compiles, and the consumer reports it where its copy writes the type.
        let it = quote! { struct S<const N: crate::Idx> { a: Wrap<N> } };
        assert_eq!(needing(it.clone()), None);
        assert_eq!(errors_of(it.clone(), &opts()), ["Wrap<N>"]);
        let all = errors_of_definition(it.clone(), &opts());
        assert_eq!(all.len(), 1, "{:?}", all);
        assert!(
            all[0].starts_with("use absolute path: 'Wrap<N>'"),
            "{:?}",
            all
        );
        assert!(all[0].contains("const N : crate::Idx"), "{:?}", all);
        let l = tabled(it.clone());
        assert!(l.impls.is_empty());
        let read: TypeLeak = syn::parse2(l.meta).unwrap();
        assert_eq!(read.referrer.errors().len(), 1);
        assert_eq!(
            read.referrer.errors()[0].reason,
            type_leak::Reason::ConstWithoutSlot
        );
        assert!(read.resolve_into(&mut item(it)).is_err());
        // Not used by a carried type: the entry is there, and its impl.
        let l = tabled(quote! { struct S<const N: crate::Idx> { a: Local, b: [u8; 4] } });
        assert!(squash(&l.impls).contains("typeType=Local;"));
    }

    #[test]
    fn with_a_repeater_every_const_error_is_carried_and_none_is_at_the_definition() {
        // No `EncodeError`: the impls of the entries cannot fail, and each type that uses a
        // const of a type that is no primitive is an error of the table.
        let it = quote! {
            struct S<const N: crate::Idx, const M: crate::Idx2> { a: Local<N>, b: Other<M> }
        };
        let l = tabled(it);
        assert!(l.impls.is_empty());
        let read: TypeLeak = syn::parse2(l.meta).unwrap();
        assert_eq!(read.referrer.errors().len(), 2);
        // One of each, with the errors of other kinds.
        let it = quote! { struct S<T: Base, const N: crate::Idx> { a: Local<N>, t: T } };
        let read: TypeLeak = syn::parse2(tabled(it.clone()).meta).unwrap();
        assert_eq!(read.referrer.errors().len(), 2);
        let it = quote! { struct S<T: Base, const N: crate::Idx> { a: Local, t: T } };
        tabled(it);
    }

    #[test]
    fn without_a_repeater_every_entry_is_listed_and_every_const_error_is_type_leaks() {
        let fix = "add `repeater = ..` to the `#[announce]`, or write these types with absolute \
                   paths";
        // The entries of the `Referrer` are listed, each once and in order (also the one that
        // names `Self`).
        let it = quote! { struct S { a: inner::G<Self>, b: Local } };
        assert_eq!(
            errors_of_definition(it, &opts()),
            [format!("{}: `inner::G<Self>`, `Local`", fix)]
        );
        // A type that uses a const of a type that is no primitive is no entry: it is not in the
        // list, and type-leak's error for it is reported at the definition.
        let it = quote! { struct S<const N: crate::Idx> { a: Local<N>, b: Other } };
        let all = errors_of_definition(it, &opts());
        assert_eq!(all.len(), 2, "{:?}", all);
        assert_eq!(all[0], format!("{}: `Other`", fix));
        assert!(
            all[1].starts_with("use absolute path: 'Local<N>'"),
            "{:?}",
            all
        );
    }

    /// `text` with the number of each trait of the repeater module (`Repeater9`) as `N`: the trait
    /// of an entry comes from a hash of its `KEY`.
    fn without_class(text: &str) -> String {
        let name = "crate::__repeater::Repeater";
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find(name) {
            out.push_str(&rest[..at + name.len()]);
            rest = rest[at + name.len()..].trim_start_matches(|c: char| c.is_ascii_digit());
            out.push('N');
        }
        out.push_str(rest);
        out
    }

    #[test]
    fn an_entry_that_names_self_has_an_impl_for_what_self_means() {
        // The impls are for `()` where the entry needs no `Self`, and an entry that names `Self`
        // gets its impl for what `Self` means: no error at the definition. A struct, an enum or a
        // union is the type itself, a trait any type that implements it.
        let impls = |it: TokenStream| without_class(&squash(&tabled(it).impls));
        let (k0, k1) = (key(0), key(1));
        assert_eq!(
            impls(quote! { struct S { a: Local<Self> } }),
            format!(
                "#[doc(hidden)]#[allow(deprecated,unknown_lints,non_local_definitions)]implcrate::__repeater::RepeaterN<(),{}>forS{{typeType=Local<Self>;}}",
                k0
            )
        );
        assert_eq!(
            impls(quote! { enum E { A(Local<Self>) } }),
            format!(
                "#[doc(hidden)]#[allow(deprecated,unknown_lints,non_local_definitions)]implcrate::__repeater::RepeaterN<(),{}>forE{{typeType=Local<Self>;}}",
                k0
            )
        );
        // The entries that do not name `Self` are for `()`, in the same item.
        assert_eq!(
            impls(quote! { struct S<T> { a: Local<Self>, b: Other<T> } }),
            format!(
                "#[doc(hidden)]#[allow(deprecated,unknown_lints,non_local_definitions)]impl<T>crate::__repeater::RepeaterN<(T,),{}>forS<T>\
                 {{typeType=Local<Self>;}}\
                 #[doc(hidden)]#[allow(deprecated,unknown_lints,non_local_definitions)]impl<T>crate::__repeater::RepeaterN<(T,),{}>for()\
                 {{typeType=Other<T>;}}",
                k0, k1
            )
        );
        assert_eq!(
            impls(quote! { trait Tr { fn f(&self) -> inner::G<Self>; } }),
            format!(
                "#[doc(hidden)]#[allow(deprecated,unknown_lints,non_local_definitions)]impl<__S:?::core::marker::Sized+Tr>crate::__repeater::RepeaterN<(),{}>for__S\
                 {{typeType=inner::G<__S>;}}",
                k0
            )
        );
        assert_eq!(
            impls(quote! { trait Tr { type A; fn f(&self) -> inner::G<Self::A>; } }),
            format!(
                "#[doc(hidden)]#[allow(deprecated,unknown_lints,non_local_definitions)]impl<__S:?::core::marker::Sized+Tr>crate::__repeater::RepeaterN<(),{}>for__S\
                 {{typeType=inner::G<<__S>::A>;}}",
                k0
            )
        );
        // The META has the entry as any other, and the copy writes it with `Self`.
        let outcome = tabled(quote! { struct S { a: Local<Self> } });
        let read: TypeLeak = syn::parse2(outcome.meta).unwrap();
        assert_eq!(entries(&read).len(), 1);
    }

    #[test]
    fn every_impl_allows_non_local_definitions() {
        // In a function body the trait of the repeater and the self type of an impl (`()`, a type
        // parameter, or an item that is not the one of the body) are not local, which rustc's
        // `non_local_definitions` reports for each impl; an anonymous `const _` around the impls
        // does not help (rustc takes it as written where it is). So each impl, of each of the three
        // kinds (for `()`, for the item and for a trait's implementors), allows the lint, and the
        // impls are not wrapped. `unknown_lints` is for a toolchain that does not know the lint.
        let allow = "#[allow(deprecated,unknown_lints,non_local_definitions)]impl";
        for (it, impls) in [
            (quote! { struct S { a: Local } }, 1),
            (quote! { struct S { a: Local<Self> } }, 1),
            (quote! { struct S<T> { a: Local<Self>, b: Other<T> } }, 2),
            (
                quote! { trait Tr { fn f(&self) -> inner::G<Self>; fn g(&self) -> Local; } },
                2,
            ),
        ] {
            let text = squash(&tabled(it.clone()).impls);
            assert_eq!(
                text.matches("implcrate").count() + text.matches("impl<").count(),
                impls
            );
            assert_eq!(text.matches(allow).count(), impls, "{}: {}", it, text);
            assert!(!text.contains("const_"), "{}: {}", it, text);
        }
    }

    /// The text of the error of a mock with a `repeater` for the type `ty`.
    fn mock_self_text(ty: &str) -> String {
        format!(
            "a `mock` with a `repeater` cannot carry a type that names `Self`, because the mock is \
             not emitted: write this type with an absolute path: `{}`",
            ty
        )
    }

    #[test]
    fn a_mock_with_a_repeater_cannot_carry_a_type_that_names_self() {
        let o = mock_with_repeater();
        // The impl of such an entry names the item, or writes its type for `Self`, and a mock is not
        // emitted: a struct, an enum and a union that are not `pub`, and the `pub` ones, and a trait.
        for it in [
            quote! { struct S { a: Wrap<Self> } },
            quote! { pub struct S { pub a: Wrap<Self> } },
            quote! { pub(crate) struct S(Wrap<Self>); },
            quote! { enum E { A(Wrap<Self>) } },
            quote! { pub enum E { A(Wrap<Self>) } },
            quote! { union U { a: ::core::mem::ManuallyDrop<Wrap<Self>> } },
            quote! { pub union U { a: ::core::mem::ManuallyDrop<Wrap<Self>> } },
            quote! { trait Tr { fn w(&self) -> Wrap<Self>; } },
            quote! { pub trait Tr { fn w(&self) -> Wrap<Self>; } },
        ] {
            assert_eq!(
                errors_of_definition(it.clone(), &o),
                [mock_self_text("Wrap<Self>")],
                "{}",
                it
            );
        }
        // An associated type of `Self` is `Self` too.
        assert_eq!(
            errors_of_definition(
                quote! { pub trait Tr { type A; fn f(&self) -> inner::G<Self::A>; } },
                &o
            ),
            [mock_self_text("inner::G<Self::A>")]
        );
        // A generic with a bound that names `Self`: the entry is `Wrap<T>`, but its impl needs `Self`.
        assert_eq!(
            errors_of_definition(
                quote! { pub struct S<T: AsRef<Self>> { pub a: Wrap<T> } },
                &o
            ),
            [mock_self_text("Wrap<T>")]
        );
    }

    #[test]
    fn a_mock_reports_each_type_that_names_self_once_and_only_those() {
        let o = mock_with_repeater();
        // The types that need no `Self` are fine, and are not in the errors. One error for each of
        // the others, in the order of the entries, once for the same text.
        let mut errors = errors_of_definition(
            quote! {
                pub struct S<T> {
                    pub a: Local,
                    pub b: Wrap<Self>,
                    pub c: Other<T>,
                    pub d: Other<Self>,
                    pub e: Wrap<Self>,
                }
            },
            &o,
        );
        errors.sort();
        assert_eq!(
            errors,
            [mock_self_text("Other<Self>"), mock_self_text("Wrap<Self>")]
        );
        assert_eq!(
            errors_of_definition(
                quote! { trait Tr { fn f(&self) -> Local; fn g(&self) -> Wrap<Self>; } },
                &o
            ),
            [mock_self_text("Wrap<Self>")]
        );
    }

    #[test]
    fn a_mock_with_a_repeater_carries_the_types_that_need_no_self() {
        let o = mock_with_repeater();
        // The impls are for `()`: no table is missing, and the item is not named.
        for it in [
            quote! { struct S { a: Local, b: Other } },
            quote! { pub struct S<T> { pub a: Local, pub b: Wrap<T> } },
            quote! { enum E { A(Local), B } },
            quote! { union U { a: ::core::mem::ManuallyDrop<Local> } },
            quote! { pub trait Tr { type A; fn f(&self) -> Local; fn g(&self) -> Wrap<u8>; } },
        ] {
            let outcome = table(&item(it.clone()), &o, 42).unwrap();
            let impls = squash(&outcome.impls);
            assert!(impls.contains("for()"), "{}: {}", it, impls);
            assert!(
                !impls.contains("forS") && !impls.contains("forE"),
                "{}",
                impls
            );
            assert!(!outcome.meta.is_empty(), "{}", it);
        }
        // An absolute type that names `Self` is no entry at all: the copy keeps it as written.
        for it in [
            quote! { pub struct S { pub a: ::p::Wrap<Self>, pub b: Local } },
            quote! { struct S { a: crate::Wrap<Self>, b: Local } },
            quote! { pub trait Tr { fn f(&self) -> ::p::Wrap<Self>; fn g(&self) -> Local; } },
        ] {
            let outcome = table(&item(it.clone()), &o, 42).unwrap();
            let impls = squash(&outcome.impls);
            assert_eq!(impls.matches("typeType=").count(), 1, "{}: {}", it, impls);
            assert!(impls.contains("typeType=Local;"), "{}: {}", it, impls);
        }
        // An item without `Self` in any entry has an empty table, as without a mock.
        let outcome = table(&item(quote! { struct S { a: u8 } }), &o, 42).unwrap();
        assert!(outcome.impls.is_empty() && !outcome.meta.is_empty());
    }

    #[test]
    fn the_same_item_that_is_not_a_mock_keeps_the_impl_that_names_it() {
        // The error is of the mock: the impl for `S` is what an item that is emitted needs.
        let it = quote! { struct S { a: Wrap<Self> } };
        let impls = squash(&tabled(it.clone()).impls);
        assert!(impls.contains("forS{typeType=Wrap<Self>;}"), "{}", impls);
        // A mock without a `repeater` has its own error, which lists the type: no new one.
        let mock = Options {
            mock: Some(syn::parse_quote!(::core::option::Option)),
            ..opts()
        };
        let errors = errors_of_definition(it, &mock);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert!(errors[0].contains("add `repeater = ..`"), "{:?}", errors);
    }

    #[test]
    fn repeater_without_relative_types_is_an_empty_table() {
        let outcome = tabled(quote! { struct S { a: u8 } });
        assert!(outcome.impls.is_empty());
        let meta = squash(&outcome.meta);
        assert!(
            meta.starts_with("type_leak(repeater=crate::__repeater,id=42u64,context=0,referrer=["),
            "{}",
            meta
        );
        // The consumer reads it back, with nothing to replace and no error: the element is there.
        let read: TypeLeak = syn::parse2(outcome.meta).unwrap();
        assert_eq!(read.projection.id, 42);
        assert_eq!(entries(&read).len(), 0);
        assert!(read.referrer.errors().is_empty());
        let it = quote! { struct S { a: u8 } };
        let mut copy = item(it.clone());
        read.resolve_into(&mut copy).unwrap();
        assert_eq!(squash(&copy), squash(&it));
    }

    #[test]
    fn the_meta_reads_back_with_the_indices_of_the_impls() {
        let outcome = tabled(quote! {
            struct S<T> { a: Local, b: Wrap<T>, c: ::other::X<u8> }
        });
        let read: TypeLeak = syn::parse2(outcome.meta).unwrap();
        let impls = squash(&outcome.impls);
        // The impls are for the entries; `::other::X<u8>` is no entry.
        assert_eq!(entries(&read).len(), 2);
        for (ix, ty) in entries(&read) {
            let nth = format!("{}>for()", key(ix.index()));
            assert!(impls.contains(&nth), "{}: {}", nth, impls);
            assert!(
                impls.contains(&format!("typeType={};", squash(&ty))),
                "{}",
                impls
            );
        }
    }

    // --- the errors of type-leak: at the definition, or in the META of a repeater ---

    /// The items of type-leak's errors of every kind that these tests use.
    fn erroneous() -> Vec<TokenStream> {
        vec![
            quote! { struct S { a: Wrap<'_>, b: u8 } },
            quote! { struct S<T: Base>(T); },
        ]
    }

    #[test]
    fn the_errors_of_type_leak_need_no_repeater() {
        // The part is copied as written and the analysis goes on: the entries of the rest are
        // there, and so is each error. No type needs a repeater for an error: they are reported or
        // carried as they are.
        for it in erroneous() {
            assert_eq!(needing(it.clone()), None, "{}", it);
            tabled(it.clone());
            assert!(!errors_of(it.clone(), &opts()).is_empty(), "{}", it);
        }
        let it = quote! { type A = Wrap<'_>; };
        assert_eq!(needing(it.clone()), None, "{}", it);
        assert_eq!(errors_of(it.clone(), &opts()).len(), 1, "{}", it);
        // A `Self` that no item declares is no error of type-leak: rustc reports it (E0411) where
        // the alias is written.
        let it = quote! { type A = Self; };
        assert_eq!(needing(it.clone()), None, "{}", it);
        assert!(errors_of(it.clone(), &opts()).is_empty(), "{}", it);
    }

    #[test]
    fn without_a_repeater_every_error_of_type_leak_is_an_error_at_the_definition() {
        for it in erroneous()
            .into_iter()
            .chain([quote! { type A = Wrap<'_>; }])
        {
            // Nothing is carried: no table, no META, and the definition fails with each error of
            // type-leak, in its own words (`syn::Error::from(ErrorItem)`) and once.
            let (referrer, _) = intern(&item(it.clone()), &opts());
            let own: Vec<String> = referrer
                .errors()
                .iter()
                .map(|e| syn::Error::from(e.clone()).to_string())
                .collect();
            assert!(!own.is_empty(), "{}", it);
            assert_eq!(errors_of_definition(it.clone(), &opts()), own, "{}", it);
        }
    }

    #[test]
    fn the_error_of_announce_and_those_of_type_leak_are_reported_at_once_without_a_repeater() {
        // A relative type (announce's error) and a relative trait path (type-leak's error),
        // and a `'_` and a macro in an array length, in one item.
        let it = quote! {
            struct S<T: Base> { a: Local, b: Wrap<'_>, c: [u8; two!()], t: T }
        };
        assert_eq!(needing(it.clone()), Some(vec!["Local".to_string()]));
        let all = errors_of_definition(it.clone(), &opts());
        assert_eq!(all.len(), 4, "{:?}", all);
        // announce's error comes first, then type-leak's errors in the order that it found them.
        assert_eq!(
            all[0],
            "add `repeater = ..` to the `#[announce]`, or write these types with absolute paths: \
             `Local`",
            "{:?}",
            all
        );
        assert!(all[1].starts_with("use absolute path: 'Base'"), "{:?}", all);
        assert!(
            all[2].starts_with("use absolute path: 'Wrap<'_>'"),
            "{:?}",
            all
        );
        assert!(all[3].starts_with("use absolute path: 'two'"), "{:?}", all);
        // A type alias takes no repeater: the same, with its own text. A `Self` there is no error
        // of type-leak: rustc reports it where the alias is written.
        let it = quote! { type A = Wrap<Local, Self>; };
        let all = errors_of_definition(it.clone(), &opts());
        assert_eq!(all.len(), 1, "{:?}", all);
        assert_eq!(
            all[0],
            "a type alias takes no `repeater`: write these types with absolute paths: `Local`",
            "{:?}",
            all
        );
    }

    #[test]
    fn nothing_to_report_is_no_meta_without_a_repeater() {
        for it in [
            quote! { struct S { a: u8, b: crate::X, c: ::std::string::String } },
            quote! { struct S<T: ::core::fmt::Debug>(T); },
            quote! { type A = u8; },
        ] {
            assert!(no_table(&item(it.clone()), &opts()));
            assert!(meta_of(it, &opts()).is_none());
        }
    }

    #[test]
    fn a_repeater_has_the_errors_in_the_meta_and_the_definition_compiles() {
        // No entry, one error: the definition compiles, with no impl, and the element is there.
        let it = quote! { struct S<T: Base>(T); };
        assert_eq!(needing(it.clone()), None);
        let l = tabled(it.clone());
        assert!(l.impls.is_empty());
        let meta = squash(&l.meta);
        assert!(
            meta.starts_with(
                "type_leak(repeater=crate::__repeater,id=42u64,context=1,referrer=[\"type-leak-format-"
            ),
            "{}",
            meta
        );
        assert!(meta.contains("@["), "{}", meta);
        let read: TypeLeak = syn::parse2(l.meta).unwrap();
        assert_eq!(read.projection.id, 42);
        assert_eq!(read.referrer.errors().len(), 1);
        assert_eq!(squash(&read.referrer.errors()[0].syntax), "Base");
        // The consumer reports it, at the cause.
        let e = read.resolve_into(&mut item(it)).unwrap_err();
        assert!(e.to_string().contains("use absolute path: 'Base'"), "{}", e);
        // Every item of type-leak's errors compiles with a repeater, and carries them all.
        for it in erroneous() {
            let read: TypeLeak = syn::parse2(tabled(it.clone()).meta).unwrap();
            assert_eq!(
                read.referrer.errors().len(),
                errors_of(it.clone(), &opts()).len(),
                "{}",
                it
            );
            assert!(read.resolve_into(&mut item(it)).is_err());
        }
    }

    #[test]
    fn a_repeater_has_the_errors_in_the_table_with_the_impls() {
        let it = quote! { struct S { a: Local, b: Wrap<'_> } };
        let l = tabled(it.clone());
        let impls = squash(&l.impls);
        assert!(impls.contains("typeType=Local;"), "{}", impls);
        let read: TypeLeak = syn::parse2(l.meta).unwrap();
        assert_eq!(read.projection.id, 42);
        assert_eq!(entries(&read).len(), 1);
        assert_eq!(read.referrer.errors().len(), 1);
        assert_eq!(squash(&read.referrer.errors()[0].syntax), "Wrap<'_>");
        // The consumer vouches for the part (it promises that it compiles as written), then the
        // table is ready.
        let mut allowed = syn::parse2::<TypeLeak>(tabled(it.clone()).meta).unwrap();
        allowed.referrer = allowed
            .referrer
            .assume(|a: &Assumption| a.starts_with(&syn::parse_quote!(Wrap)));
        assert!(allowed.referrer.errors().is_empty());
        let mut copy = item(it);
        allowed.resolve_into(&mut copy).unwrap();
        // `Local` is the call of the macro of the repeater module; `Wrap<'_>` is as written.
        let projection = Projection::new(syn::parse_quote!(crate::__repeater), 42);
        let (entry, _, context) = allowed.referrer.iter().next().unwrap();
        let call = projection
            .of(&syn::parse_quote!(Self), context, entry)
            .unwrap();
        assert_eq!(
            squash(&copy),
            squash(quote! { struct S { a: #call, b: Wrap<'_> } })
        );
        assert!(read.resolve_into(&mut copy.clone()).is_err());
    }

    #[test]
    fn every_error_of_type_leak_is_reported_by_the_consumer_at_once() {
        let it = quote! {
            trait T<const N: usize = { Self::X }> {
                fn f(&self, a: *const dyn Tr<'_>);
                fn g<'x>(&self, b: Wrap<'x>) -> &'x u8;
                fn h(&self) -> [u8; two!()];
                fn z(&self) -> Local;
            }
        };
        // Without a repeater the entry and every error are reported at the definition at once:
        // the error of announce first, then the three errors of type-leak.
        assert_eq!(needing(it.clone()), Some(vec!["Local".to_string()]));
        assert_eq!(errors_of_definition(it.clone(), &opts()).len(), 4);
        let l = tabled(it.clone());
        let read: TypeLeak = syn::parse2(l.meta).unwrap();
        let e = read.resolve_into(&mut item(it)).unwrap_err();
        // One error each, combined.
        let all: Vec<String> = e.into_iter().map(|e| e.to_string()).collect();
        assert_eq!(all.len(), 3, "{:?}", all);
    }
}
