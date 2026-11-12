//! Type context of a definition: `#[announce(repeater = path)]` and the
//! type-leak table.
//!
//! On the cfg-evaluated item, type-leak finds the types that would not
//! resolve at a caller: relative paths such as `Local` or `super::X`. The
//! analysis is type-leak's own (`Leaker` and `LeakerResult`), and so are its rules (`rules()`):
//! `crate::` paths, every absolute path (`::std::vec::Vec<u8>`, `::other::X`: the same crate on
//! both sides), primitives with `allow_primitive`, and with `allow_std_prelude = true` the
//! prelude names (`Rules::prelude()`: the prelude of every edition, as of Rust 1.56, so `Sized`
//! is one of them, and `TryFrom`, `TryInto` and `FromIterator` are not). announce adds nothing
//! to them. A bare `?Sized` needs no rule. For a trait, `Leaker::check_values` is on, so the
//! defaults of associated consts are read too, but not the bodies of provided methods
//! (`Leaker::check_bodies` stays off), as announce does not analyse them. Inline modules are not
//! analysed.
//!
//! The result of the analysis is a [`LeakerResult`]: the `Referrer`, which lists
//! the *entries* (the types that depend on where they are written), and the errors
//! for the parts that no table can carry (a relative trait path in a bound, a relative value
//! path, `'_`, a name that the rules do not allow, ..). type-leak recovers from such an error:
//! the part is copied as written and the analysis goes on. What happens to the errors depends on
//! the `repeater`:
//!
//! - With a `repeater` the definition carries them. They travel in the META inside the
//!   `LeakerResult`, and the consumer decides: it reports them (`Entry::item_resolved`), or
//!   allows them (type-leak's `allow`, `ignore` and `ignore_if` on `TypeLeak::result`), or has
//!   `announce::same_context!` accept them for a call in the item's module. For the last, a table
//!   with errors comes with a private marker next to the item ([`Outcome::has_errors`]).
//! - Without a `repeater` nothing is carried. Every error of type-leak is an error at the
//!   definition, in type-leak's own words and at its own tokens, and so is every entry (a
//!   relative type): without a repeater every path must resolve everywhere. All of them are
//!   reported at once.
//!
//! The analysis also gives the check of the primitive names (`Leaker::assertions()`): a
//! primitive name that a callback copies as written (`u8`, with `Rules::primitive()` and as the
//! type of a const parameter; also in a part that an error makes copied as written) means the
//! primitive there, and the module of the definition may shadow it (`struct u8;`). The check is a
//! `const _` item that does not compile in such a module. It is emitted at the definition
//! whenever the item is analysed, with a table or without one: [`Outcome::assertions`].
//!
//! announce's own failures are these, and each is an error at the definition, at its tokens,
//! reported at once with the errors of type-leak ([`definition_error`]):
//! - an entry without a `repeater = ..` ([`WITHOUT_REPEATER`]), or in a type alias
//!   ([`ALIAS`]; aliases get no table),
//! - an entry that has no impl: its type needs `Self`, or a const generic that is not
//!   of a primitive type ([`NOT_PRIMITIVE`]).
//!
//! The repeater is the trait that `define_repeater!` (type-leak's
//! `repeater_definition()`) defines in the definer's crate. Each entry `I` of the
//! `Referrer` gets an impl of it, written by type-leak
//! (`LeakerResult::repeater_impls`):
//!
//! ```text
//! impl<P..> REPEATER<(ARGS..), KEY> for () { type Type = T_I; }
//! ```
//!
//! where `KEY` is `Projection::key(I)` (the `id` of the table in its high 64 bits, `I` in
//! the low ones), `P..` are the generics of the *context of that entry* (the scope where
//! the type is written: the item, a method, a GAT) and `ARGS` encodes the ones the type
//! uses; const generics of every primitive type go through the repeater's const slots (a
//! `u128` is the `KEY` itself). The payload stays the original item. The META of the entry
//! is
//!
//! ```text
//! type_leak(repeater = .., id = .., context = .., result = [..])
//! ```
//!
//! `result` is the `LeakerResult` as type-leak serializes it: the `Referrer`, then the
//! errors that remain. The element is there for every definition with a `repeater`, with
//! errors or without, and with an empty `Referrer` where there is no entry. A definition
//! without a `repeater` has no `type_leak(..)` element: there is no impl behind it, and an
//! error of type-leak is an error at the definition. A callback rewrites the payload with it
//! (`announce::format::Entry::item_resolved`).

use crate::format::ignored_view;
use crate::format::TypeLeak;
use crate::options::Options;
use proc_macro2::{Span, TokenStream};
use syn::{Item, ItemImpl, Path, Result, Type};
use template_quote::ToTokens;
use type_leak::{ContextId, LeakerResult, Projection, Referrer, Rules};

/// What [`table`] makes of an item: the table, and the check that goes with the definition.
#[derive(Default)]
pub(crate) struct Outcome {
    /// Impls emitted at the definition site. Empty for an item without a table.
    pub(crate) impls: TokenStream,
    /// `type_leak(repeater = .., id = .., context = .., result = [..])`: the META of an item with
    /// a `repeater` (also where it has no entry and no error: the table is empty). Empty for an
    /// item without one: nothing is carried there, and what a table would have to carry is an
    /// error.
    pub(crate) meta: TokenStream,
    /// Whether the `result` has errors of type-leak: the parts that a callback copies as written,
    /// which resolve in the item's module only. The definition gets the marker that
    /// `announce::same_context!` looks for (`generate::here_marker`, keyed by the `id` of the
    /// table). `false` for an item without a table.
    pub(crate) has_errors: bool,
    /// type-leak's check that the primitive names that a callback copies as written (`u8`) are
    /// the primitives in the module of the definition (`Leaker::assertions()`). Empty where none
    /// is copied. It belongs to the definition whether the item has a table or not.
    pub(crate) assertions: TokenStream,
}

/// The repeater must be a local trait (`crate::..` / `$crate::..`): the table
/// implements it for `()`, which the orphan rule only allows for a local
/// trait. Callers resolve it through `$crate`.
pub(crate) fn check_repeater(repeater: &Path) -> Result<()> {
    let first = repeater.segments.first().map(|s| s.ident.to_string());
    if repeater.leading_colon.is_none()
        && matches!(first.as_deref(), Some("crate") | Some("$crate"))
    {
        Ok(())
    } else {
        Err(syn::Error::new_spanned(
            repeater,
            "`repeater` must be a trait of this crate, written `crate::path::to::Repeater` \
             (callers resolve it through `$crate`, and the table implements it for `()`, \
             which the orphan rule only allows for a local trait)",
        ))
    }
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
/// every absolute path (`::std` and `::alloc`, and the other crates, are the same crate on both
/// sides, so a type of them is no entry, and only the relative types inside it are carried);
/// primitives with `allow_primitive`; the prelude with `allow_std_prelude`. Nothing else.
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
/// union, a trait or a type alias). It gives what type-leak found (the entries and the errors that
/// it recovers from, which stay in the result: they are the consumer's to report), the top-level
/// context of the item in it, and `Leaker::assertions()`: the check that the primitive names
/// copied as written are not shadowed in the module of the item, to emit there. The check is
/// empty if no such name is copied.
fn intern(item: &Item, opts: &Options) -> (LeakerResult, ContextId, TokenStream) {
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
    // `result()` consumes the Leaker, so the check of the primitive names is taken first.
    let assertions = leaker.assertions();
    // The same type text is one entry per context (method generics with different bounds, a
    // generic named like a type): each has its own impl and its own arguments. The Referrer is of
    // what type-leak could intern, whatever it refused.
    (leaker.result(), context, assertions)
}

// The reasons of a cause that announce itself reports: the first two are names that resolve in the
// item's module only, `NOT_PRIMITIVE` a const generic of another type than a primitive. The
// others are phrases of `encode_error`, which cannot be carried either. (The errors of type-leak
// are no cause. With a `repeater` they are in the `type_leak(..)` META, and the consumer reports
// them. Without one they are reported at the definition beside the causes, as they are.)
const WITHOUT_REPEATER: &str = "without `repeater`";
const ALIAS: &str = "with a relative path in a type alias";
const NOT_PRIMITIVE: &str = "with a const generic that is not of a primitive type";

/// What the definer cannot carry: tokens of the definition, and a short phrase that tells a name
/// that resolves in the module only ([`WITHOUT_REPEATER`], [`ALIAS`]) from what no table can
/// carry.
struct Culprit {
    /// The offending tokens as written, with their spans.
    tokens: TokenStream,
    reason: String,
}

impl Culprit {
    fn new(tokens: impl ToTokens, reason: impl Into<String>) -> Self {
        Culprit {
            tokens: tokens.to_token_stream(),
            reason: reason.into(),
        }
    }

    /// Whether the cause is a name that resolves in the item's module only.
    fn is_scope(&self) -> bool {
        matches!(self.reason.as_str(), WITHOUT_REPEATER | ALIAS)
    }

    /// ` (why)` for a message; nothing for [`WITHOUT_REPEATER`], which the fix already says.
    fn why(&self) -> String {
        match self.reason.as_str() {
            WITHOUT_REPEATER => String::new(),
            reason => format!(" ({})", reason.strip_prefix("with ").unwrap_or(reason)),
        }
    }

    /// What the definer can do about the cause.
    fn fix(&self) -> &'static str {
        match self.reason.as_str() {
            WITHOUT_REPEATER => {
                "add `repeater = ..` to the `#[announce]`, or write the path absolutely"
            }
            NOT_PRIMITIVE => "use a primitive type for the const parameter",
            _ => "write the path absolutely",
        }
    }
}

/// One error per cause, at its tokens in the item: "TYPE cannot be named outside its module
/// (WHY): FIX" for a name that resolves in the module only, "TYPE cannot be carried (WHY): FIX"
/// for the others. Then `leak`, the errors of type-leak, each in type-leak's own words and at its
/// own tokens (`syn::Error::from(LeakerResultError)`). At least one of them is there.
fn definition_error(causes: &[Culprit], leak: Option<syn::Error>) -> syn::Error {
    let own = causes.iter().map(|c| {
        // The tokens as the definer reads them.
        let ty = tidy(&c.tokens.to_string()).replace("$crate", "crate");
        let clause = if c.is_scope() {
            "cannot be named outside its module"
        } else {
            "cannot be carried"
        };
        let message = format!("`{}` {}{}: {}", ty, clause, c.why(), c.fix());
        syn::Error::new_spanned(&c.tokens, message)
    });
    let mut errors = own.chain(leak);
    let mut all = errors.next().expect("a definition error has a cause");
    for e in errors {
        all.combine(e);
    }
    all
}

/// Whether the causes are at the same tokens, also where they are written: `{:?}` of tokens has
/// the spans of a proc macro (and none in a test build, where the text alone tells them apart).
fn at_same_tokens(a: &Culprit, b: &Culprit) -> bool {
    format!("{:?}", a.tokens) == format!("{:?}", b.tokens)
}

/// Why an entry is an error where no repeater carries it.
fn unrepeated(item: &Item) -> &'static str {
    if matches!(item, Item::Type(_)) {
        ALIAS
    } else {
        WITHOUT_REPEATER
    }
}

/// An error of type-leak's encoders, as a cause. `entry` is the type of the entry that has no
/// impl.
fn encode_error(e: type_leak::EncodeError, entry: &Type) -> Culprit {
    use type_leak::EncodeError;
    match &e {
        EncodeError::UnsupportedConstType(ty) => Culprit::new(ty, NOT_PRIMITIVE),
        EncodeError::UnexpectedArgument(arg) => {
            Culprit::new(arg, "with a generic argument that cannot be encoded")
        }
        EncodeError::MissingArgument(param) => {
            Culprit::new(param, "with a generic parameter that has no argument")
        }
        EncodeError::UnboundedTraitObject(ty) => {
            Culprit::new(ty, "with a trait object that has no lifetime bound")
        }
        EncodeError::NeedsSelf(_) => Culprit::new(entry, "with `Self` in a carried type"),
        _ => Culprit::new(entry, format!("with a type that cannot be encoded ({})", e)),
    }
}

/// The causes that keep an entry from having an impl, each once: a const generic that several
/// entries use stops them all. Every entry of `referrer` is looked at, so the causes are all there
/// is, not the first (`repeater_impls` stops at the first error). It encodes every entry, which is
/// work for nothing for a table that gets its impls: [`table`] runs it only after `repeater_impls`
/// has failed, to list every cause in the error at the definition.
fn encode_errors(referrer: &Referrer, projection: &Projection) -> Vec<Culprit> {
    let unit: Type = syn::parse_quote!(());
    let mut errors = Vec::<Culprit>::new();
    for (entry, ty, context) in referrer.iter() {
        if let Err(e) = projection.of(&unit, context, entry) {
            let e = encode_error(e, ty);
            if !errors
                .iter()
                .any(|x| x.reason == e.reason && at_same_tokens(x, &e))
            {
                errors.push(e);
            }
        }
    }
    errors
}

/// The causes that `item` has no table: each entry of `result` without a `repeater` (every one is
/// a cause there, which a type alias has none of), else each entry that has no impl. Empty where
/// the item gets a table, or has nothing for one. With a `repeater` that is [`encode_errors`],
/// which [`table`] asks for only after `repeater_impls` has failed.
fn culprits_of(
    item: &Item,
    projection: Option<&Projection>,
    result: &LeakerResult,
) -> Vec<Culprit> {
    // The entries are listed here only: the table that gets its impls needs no list, for
    // `repeater_impls` has its own. The Referrer is needed while errors of type-leak remain, and
    // `finish()` is the only way to it: look at it with every error ignored. That makes the parts
    // whole, and removes only an entry that has an error of its own (`NestedSelfInBounds`, which
    // needs a nested item that the `intern_*` calls never see), so the entries are those the impls
    // are written for (`result.repeater_impls()`, on the result itself).
    let referrer = ignored_view(result);
    match projection {
        Some(projection) => encode_errors(&referrer, projection),
        None => {
            let reason = unrepeated(item);
            let mut causes = Vec::<Culprit>::new();
            for (_, ty, _) in referrer.iter() {
                let c = Culprit::new(ty, reason);
                if !causes.iter().any(|x| at_same_tokens(x, &c)) {
                    causes.push(c);
                }
            }
            causes
        }
    }
}

/// Enforces `repeater` when it is needed, and builds the table, or reports why there is none
/// ([`definition_error`]). The check of type-leak that the primitive names are not shadowed
/// (`Leaker::assertions()`) belongs to the definition, so it is in the outcome for every item that
/// is analysed, with a table or without one.
///
/// Without a `repeater` nothing is carried, so the item has no table, or no definition: every
/// cause and every error of type-leak is an error at the definition, all at once. With one, the
/// table has the impls and the META, with the errors of type-leak in it for the consumer; only
/// what has no impl is an error here. The impls come first (`LeakerResult::repeater_impls`). It
/// fails wherever `Projection::of` fails for an entry of the result (it goes by the same entries,
/// contexts and projection, and an entry that needs `Self` has no impl for the marker), so an
/// entry that has no impl is found by its failing, and only then does [`encode_errors`] list every
/// cause for the error at the definition.
pub(crate) fn table(item: &Item, opts: &crate::options::Options, random: u64) -> Result<Outcome> {
    let repeater = opts.repeater.as_ref();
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
    let (result, context, assertions) = intern(item, opts);
    let projection = match repeater {
        Some(repeater) => TypeLeak::projection_of(repeater.clone(), random),
        None => {
            let causes = culprits_of(item, None, &result);
            let leak = result.finish().err().map(syn::Error::from);
            if causes.is_empty() && leak.is_none() {
                return Ok(Outcome {
                    assertions,
                    ..Outcome::default()
                });
            }
            return Err(definition_error(&causes, leak));
        }
    };
    let written = match result.repeater_impls(&projection) {
        Ok(written) => written,
        Err(e) => {
            let causes = culprits_of(item, Some(&projection), &result);
            if !causes.is_empty() {
                return Err(definition_error(&causes, None));
            }
            // `repeater_impls` fails for an entry that the ignored view does not list (it drops an
            // entry that has an error of its own, which an item without nested items never has):
            // its error is all there is. No more than a guard.
            let ty: Type = syn::parse_quote!(());
            return Err(definition_error(&[encode_error(e, &ty)], None));
        }
    };
    let mut impls = TokenStream::new();
    for r in written {
        let mut imp: ItemImpl = r.into();
        imp.attrs.push(syn::parse_quote!(#[doc(hidden)]));
        imp.to_tokens(&mut impls);
    }
    let has_errors = !result.errors().is_empty();
    let table = TypeLeak::new(projection, context, result);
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
    let projection = same(&read.projection, &table.projection);
    // The result does not compare as a whole: its errors, and its Referrer the same way for both.
    let same_result = read.result.errors() == table.result.errors()
        && ignored_view(&read.result) == ignored_view(&table.result);
    if projection && read.context == table.context && same_result {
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
    use template_quote::quote;
    use type_leak::{Cause, Place};

    fn item(ts: TokenStream) -> Item {
        syn::parse2(ts).unwrap()
    }

    fn opts() -> Options {
        Options::default()
    }

    fn with_repeater() -> Options {
        Options {
            repeater: Some(syn::parse_quote!(crate::R)),
            ..Options::default()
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
        let (result, ..) = intern(&item(it), o);
        ignored_view(&result)
            .iter()
            .map(|(_, t, _)| squash(t))
            .collect()
    }

    /// The errors that type-leak finds in `it`: the text of each cause.
    fn errors_of(it: TokenStream, o: &Options) -> Vec<String> {
        let (result, ..) = intern(&item(it), o);
        result.errors().iter().map(|e| squash(&e.cause)).collect()
    }

    /// Whether type-leak finds nothing in `it`: no entry and no error.
    fn clean(it: TokenStream, o: &Options) -> bool {
        let (result, ..) = intern(&item(it), o);
        let clean = ignored_view(&result).iter().next().is_none() && result.errors().is_empty();
        clean
    }

    /// A reason in a word, to write the causes of an item in a line.
    fn tag(reason: &str) -> &str {
        match reason {
            WITHOUT_REPEATER => "relative",
            ALIAS => "alias",
            NOT_PRIMITIVE => "const",
            "with `Self` in a carried type" => "self",
            other => other.trim_start_matches("with "),
        }
    }

    /// `ty` is the one relative type of `it`: an error without a repeater, an entry and an
    /// impl with one.
    fn carried(it: TokenStream, ty: &str) {
        assert_eq!(causes(it.clone()), [format!("{}: relative", ty)], "{}", it);
        assert_eq!(analysed(it.clone(), &with_repeater()), [ty], "{}", it);
        let impls = squash(&tabled(it.clone()).impls);
        assert!(
            impls.contains(&format!("typeType={};", ty)),
            "{}: {}",
            it,
            impls
        );
    }

    /// What keeps `it` from having a table, as `tokens: reason` for each cause; nothing if it
    /// has one or finds nothing.
    fn causes_with(it: TokenStream, o: &Options) -> Vec<String> {
        let it = item(it);
        let projection = o
            .repeater
            .as_ref()
            .map(|repeater| TypeLeak::projection_of(repeater.clone(), 1));
        let (result, ..) = intern(&it, o);
        culprits_of(&it, projection.as_ref(), &result)
            .iter()
            .map(|e| format!("{}: {}", squash(&e.tokens), tag(&e.reason)))
            .collect()
    }

    fn causes(it: TokenStream) -> Vec<String> {
        causes_with(it, &opts())
    }

    /// The errors that `table` reports at the definition of `it`, a text each.
    fn errors_of_definition(it: TokenStream, o: &Options) -> Vec<String> {
        let e = table(&item(it), o, 99).err().expect("an error");
        e.into_iter().map(|e| e.to_string()).collect()
    }

    /// The rows of a table, `item => text`, a line each.
    fn pairs(table: &str) -> impl Iterator<Item = (&str, &str)> {
        table.lines().filter_map(|l| l.split_once(" => "))
    }

    fn rows(table: &str) -> impl Iterator<Item = (TokenStream, &str)> {
        pairs(table).map(|(it, text)| (it.parse().unwrap(), text))
    }

    /// The causes of each row, `item => cause | cause`.
    fn check(table: &str, o: &Options) {
        for (it, want) in rows(table) {
            assert_eq!(causes_with(it.clone(), o).join(" | "), want, "{}", it);
        }
    }

    /// The table of `it` with the repeater `crate::R` and the id 42.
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
        let projection = TypeLeak::projection_of(syn::parse_quote!(crate::R), 42);
        let entry: type_leak::EntryId = syn::parse_str(&nth.to_string()).unwrap();
        format!("{}u128", projection.key(entry))
    }

    /// The entries of `table`, with its errors ignored in a copy.
    fn entries(table: &TypeLeak) -> Vec<(type_leak::EntryId, Type)> {
        ignored_view(&table.result)
            .iter()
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
    fn check_repeater_accepts_crate_paths_only() {
        for ok in ["crate::R", "crate::m::R"] {
            let p: Path = syn::parse_str(ok).unwrap();
            assert!(check_repeater(&p).is_ok(), "{}", ok);
        }
        for bad in [
            "::other::R",
            "R",
            "other::R",
            "self::R",
            "super::R",
            "::crate::R",
            "::R",
        ] {
            let p: Path = syn::parse_str(bad).unwrap();
            let e = check_repeater(&p).unwrap_err().to_string();
            assert!(
                e.contains("`repeater` must be a trait of this crate"),
                "{}: {}",
                bad,
                e
            );
        }
    }

    #[test]
    fn options_parse_runs_check_repeater() {
        let o: Options = syn::parse_quote!(repeater = crate::R);
        assert!(o.repeater.is_some());
        let e = syn::parse2::<Options>(quote! { repeater = ::other::R })
            .err()
            .unwrap();
        assert!(
            e.to_string().contains("must be a trait of this crate"),
            "{}",
            e
        );
    }

    #[test]
    fn type_alias_with_a_relative_type_is_a_cause() {
        assert_eq!(causes(quote! { type A = Local; }), ["Local: alias"]);
        assert_eq!(causes(quote! { type B<T> = Wrap<T>; }), ["Wrap<T>: alias"]);
        // A prelude name is relative too.
        assert_eq!(causes(quote! { type C = Vec<u8>; }), ["Vec<u8>: alias"]);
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
        assert_eq!(causes(it), ["Local: relative"]);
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
    fn relative_type_without_repeater_is_a_cause() {
        assert_eq!(
            causes(quote! { struct S { a: Local } }),
            ["Local: relative"]
        );
        // Every type that needed a table, once each.
        assert_eq!(
            causes(quote! { struct S { a: Local, b: Other, c: Local, d: u8 } }),
            ["Local: relative", "Other: relative"]
        );
    }

    #[test]
    fn a_cause_is_an_error_at_the_definition_that_says_what_to_do() {
        let fix = "add `repeater = ..` to the `#[announce]`, or write the path absolutely";
        // A relative type: the cause is the type that depends on where it is written, as the
        // definer wrote it.
        for (it, ty) in rows(
            "
            pub struct S { pub a: Local } => Local
            pub struct S { pub a: [u8; N] } => [u8 ; N]
        ",
        ) {
            let message = format!("`{}` cannot be named outside its module: {}", ty, fix);
            assert_eq!(
                errors_of_definition(it.clone(), &opts()),
                [message],
                "{}",
                it
            );
        }
        // One error for each cause, all at once.
        let errors = errors_of_definition(
            quote! { struct S { a: Local, b: Other, c: Local } },
            &opts(),
        );
        assert_eq!(errors.len(), 2, "{:?}", errors);
        assert!(errors[0].starts_with("`Local` cannot") && errors[1].starts_with("`Other` cannot"));
        // A type alias takes no `repeater`; a const generic that is not of a primitive type.
        assert_eq!(
            errors_of_definition(quote! { type A<T> = Wrap<T>; }, &opts()),
            [
                "`Wrap<T>` cannot be named outside its module (a relative path in a type alias): \
                 write the path absolutely"
            ]
        );
        let it = quote! { struct S<const N: crate::Idx> { a: Wrap<N> } };
        assert_eq!(
            errors_of_definition(it, &with_repeater()),
            [
                "`crate::Idx` cannot be carried (a const generic that is not of a primitive \
                 type): use a primitive type for the const parameter"
            ]
        );
    }

    #[test]
    fn the_texts_of_the_definition_error_follow_the_reason() {
        let tokens = |s: &str| s.parse::<TokenStream>().unwrap();
        let causes = [
            Culprit::new(tokens("A"), WITHOUT_REPEATER),
            Culprit::new(tokens("B < T >"), ALIAS),
            Culprit::new(tokens("crate :: Idx"), NOT_PRIMITIVE),
            Culprit::new(
                tokens("Odd"),
                "with a generic argument that cannot be encoded",
            ),
            Culprit::new(tokens("Odd2"), "with a type that cannot be encoded (x)"),
            Culprit::new(
                tokens("inner :: G < Self >"),
                "with `Self` in a carried type",
            ),
        ];
        let errors: Vec<String> = definition_error(&causes, None)
            .into_iter()
            .map(|e| e.to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "`A` cannot be named outside its module: add `repeater = ..` to the \
                 `#[announce]`, or write the path absolutely",
                "`B<T>` cannot be named outside its module (a relative path in a type alias): \
                 write the path absolutely",
                "`crate::Idx` cannot be carried (a const generic that is not of a primitive \
                 type): use a primitive type for the const parameter",
                "`Odd` cannot be carried (a generic argument that cannot be encoded): \
                 write the path absolutely",
                "`Odd2` cannot be carried (a type that cannot be encoded (x)): \
                 write the path absolutely",
                "`inner::G<Self>` cannot be carried (`Self` in a carried type): \
                 write the path absolutely",
            ]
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
        assert_eq!(impls.matches("for()").count(), 2, "{}", impls);
        // The arguments come first: `Repeater<ARGS, KEY>`.
        for nth in 0..2 {
            let path = format!("crate::R<(),{}>for()", key(nth));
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
                "type_leak(repeater=crate::R,id=42u64,context=1,result=[\"type-leak-format-"
            ),
            "{}",
            meta
        );
    }

    #[test]
    fn an_alias_as_the_type_of_a_const_generic_is_a_cause() {
        // An absolute alias is fine for the analysis, but cannot be encoded.
        let it = quote! { struct S<const N: crate::Idx> { a: Wrap<N> } };
        assert_eq!(causes_with(it, &with_repeater()), ["crate::Idx: const"]);
        // Not used by a carried type: nothing to encode.
        tabled(quote! { struct S<const N: crate::Idx> { a: Local, b: [u8; 4] } });
    }

    #[test]
    fn every_encode_cause_is_reported_at_once() {
        // The causes are announce's: the entries that have no impl. The errors of type-leak
        // (`T: Base`, `M`, `Wrap<'_>`) are the consumer's, and are no cause here.
        check("
            struct S<T: Base, const N: crate::Idx> { a: Local<N>, t: T } => crate::Idx: const
            struct S<T: Base, const N: crate::Idx> { a: Local<N>, b: Wrap<'_>, t: T } => crate::Idx: const
            enum E<const N: crate::Idx> { A = M, B(Local<N>) } => crate::Idx: const
            struct S<const N: crate::Idx, const M: crate::Idx2> { a: Local<N>, b: Other<M> } => crate::Idx: const | crate::Idx2: const
            struct S<T: Base, const N: crate::Idx> { a: Local, t: T } =>
            struct S { a: inner::G<Self>, b: Other<Self> } => Other<Self>: self | inner::G<Self>: self
            struct S<T> { a: Local<T>, b: inner::G<Self> } => inner::G<Self>: self
            struct S<const N: crate::Idx> { a: Local<N>, b: inner::G<Self> } => crate::Idx: const
        ", &with_repeater());
        // One cause makes several entries fail, and is one error.
        check("
            struct S<T: Base, const N: crate::Idx> { a: Local<N>, b: Other<N>, t: T } => crate::Idx: const
        ", &with_repeater());
        // Without a repeater there is no table to write: every entry is a cause of its own.
        check(
            "
            struct S<T: Base, const N: crate::Idx> { a: Local<N>, t: T } => Local<N>: relative
            struct S { a: inner::G<Self>, b: Local } => inner::G<Self>: relative | Local: relative
        ",
            &opts(),
        );
        let errors = errors_of_definition(
            quote! { struct S<const N: crate::Idx, const M: crate::Idx2> { a: Local<N>, b: Other<M> } },
            &with_repeater(),
        );
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn an_entry_that_names_self_has_no_impl() {
        // The impls are for `()`, which `Self` is not: the entry cannot be written.
        let errors =
            errors_of_definition(quote! { struct S { a: inner::G<Self> } }, &with_repeater());
        assert_eq!(
            errors,
            ["`inner::G<Self>` cannot be carried (`Self` in a carried type): write the path absolutely"]
        );
        // A trait: `Self` is the implementor.
        check(
            "
            trait Tr { fn f(&self) -> inner::G<Self>; } => inner::G<Self>: self
            trait Tr { type A; fn f(&self) -> inner::G<Self::A>; } => inner::G<Self::A>: self
        ",
            &with_repeater(),
        );
    }

    #[test]
    fn repeater_without_relative_types_is_an_empty_table() {
        let outcome = tabled(quote! { struct S { a: u8 } });
        assert!(outcome.impls.is_empty());
        let meta = squash(&outcome.meta);
        assert!(
            meta.starts_with("type_leak(repeater=crate::R,id=42u64,context=0,result=["),
            "{}",
            meta
        );
        // The consumer reads it back, with nothing to replace and no error: the element is there.
        let read: TypeLeak = syn::parse2(outcome.meta).unwrap();
        assert_eq!(read.projection.id, 42);
        assert_eq!(entries(&read).len(), 0);
        assert!(read.result.errors().is_empty());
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
    fn the_errors_of_type_leak_are_no_cause_of_announce() {
        // The part is copied as written and the analysis goes on: the entries of the rest are
        // there, and so is each error. None of them is announce's own cause, with a repeater or
        // without one: the errors are reported or carried as they are.
        for it in erroneous() {
            assert!(causes(it.clone()).is_empty(), "{}", it);
            assert!(
                causes_with(it.clone(), &with_repeater()).is_empty(),
                "{}",
                it
            );
            assert!(!errors_of(it.clone(), &opts()).is_empty(), "{}", it);
        }
        let it = quote! { type A = Self; };
        assert!(causes(it.clone()).is_empty(), "{}", it);
        assert_eq!(errors_of(it.clone(), &opts()).len(), 1, "{}", it);
    }

    #[test]
    fn without_a_repeater_every_error_of_type_leak_is_an_error_at_the_definition() {
        for it in erroneous()
            .into_iter()
            .chain([quote! { type A = Self; }, quote! { type A = Wrap<'_>; }])
        {
            // Nothing is carried: no table, no META, and the definition fails with each error of
            // type-leak, in its own words (`syn::Error::from(ErrorItem)`) and once.
            let (result, ..) = intern(&item(it.clone()), &opts());
            let own: Vec<String> = result
                .errors()
                .iter()
                .map(|e| syn::Error::from(e.clone()).to_string())
                .collect();
            assert!(!own.is_empty(), "{}", it);
            assert_eq!(errors_of_definition(it.clone(), &opts()), own, "{}", it);
        }
    }

    #[test]
    fn all_the_causes_of_an_item_are_reported_at_once_without_a_repeater() {
        // A relative type (announce's own cause) and a relative trait path (type-leak's error),
        // and a `'_` and a macro in an array length, in one item.
        let it = quote! {
            struct S<T: Base> { a: Local, b: Wrap<'_>, c: [u8; two!()], t: T }
        };
        assert_eq!(causes(it.clone()), ["Local: relative"]);
        let all = errors_of_definition(it.clone(), &opts());
        assert_eq!(all.len(), 4, "{:?}", all);
        // announce's causes come first, then type-leak's errors in the order that it found them.
        assert!(
            all[0].starts_with("`Local` cannot be named outside its module: add `repeater = ..`"),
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
        // A type alias takes no repeater: the same, with its own cause.
        let it = quote! { type A = Wrap<Local, Self>; };
        let all = errors_of_definition(it.clone(), &opts());
        assert_eq!(all.len(), 2, "{:?}", all);
        assert!(
            all[0].contains("`Local` cannot be named outside its module"),
            "{:?}",
            all
        );
        assert!(all[0].contains("in a type alias"), "{:?}", all);
        assert!(
            all[1].starts_with("`Self` has no meaning here"),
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
        assert!(causes_with(it.clone(), &with_repeater()).is_empty());
        let l = tabled(it.clone());
        assert!(l.impls.is_empty());
        let meta = squash(&l.meta);
        assert!(
            meta.starts_with(
                "type_leak(repeater=crate::R,id=42u64,context=1,result=[\"type-leak-format-"
            ),
            "{}",
            meta
        );
        assert!(meta.contains("@["), "{}", meta);
        let read: TypeLeak = syn::parse2(l.meta).unwrap();
        assert_eq!(read.projection.id, 42);
        assert_eq!(read.result.errors().len(), 1);
        assert_eq!(squash(&read.result.errors()[0].cause), "Base");
        // The consumer reports it, at the cause.
        let e = read.resolve_into(&mut item(it)).unwrap_err();
        assert!(e.to_string().contains("use absolute path: 'Base'"), "{}", e);
        // Every item of type-leak's errors compiles with a repeater, and carries them all.
        for it in erroneous() {
            let read: TypeLeak = syn::parse2(tabled(it.clone()).meta).unwrap();
            assert_eq!(
                read.result.errors().len(),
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
        assert_eq!(read.result.errors().len(), 1);
        assert_eq!(squash(&read.result.errors()[0].cause), "Wrap<'_>");
        // The consumer allows the part (it promises that it compiles as written), then the table
        // is ready.
        let mut allowed = read.clone();
        allowed.result = allowed
            .result
            .allow(|cause: &Cause, _: Place| cause.starts_with(&syn::parse_quote!(Wrap)));
        assert!(allowed.result.errors().is_empty());
        let mut copy = item(it);
        allowed.resolve_into(&mut copy).unwrap();
        let key: TokenStream = key(0).parse().unwrap();
        assert_eq!(
            squash(&copy),
            squash(quote! { struct S { a: <() as crate::R<(), #key>>::Type, b: Wrap<'_> } })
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
        // the entry (announce's cause) first, then the three errors of type-leak.
        assert_eq!(causes(it.clone()), ["Local: relative"]);
        assert_eq!(errors_of_definition(it.clone(), &opts()).len(), 4);
        let l = tabled(it.clone());
        let read: TypeLeak = syn::parse2(l.meta).unwrap();
        let e = read.resolve_into(&mut item(it)).unwrap_err();
        // One error each, combined.
        let all: Vec<String> = e.into_iter().map(|e| e.to_string()).collect();
        assert_eq!(all.len(), 3, "{:?}", all);
    }
}
