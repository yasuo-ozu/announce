use crate::format::{Meta, META_NAME};
use proc_macro2::{Ident, TokenStream};
use syn::parse::{Parse, ParseStream, Parser};
use syn::{Error, LitBool, Path, Result, Token};
use template_quote::{quote, ToTokens};

/// One check or `meta` entry of the attribute: `path` or `path(args)`. It is
/// [`format::Meta`](crate::format::Meta), the element that a trampoline lists in its `META`.
///
/// As a check (`#[announce(my_lib::check(args))]`) it runs at the definition, once, with `args`
/// and the item as written (`announce::check::checker`). As a `meta` entry it is only listed in
/// `META`.
pub type Check = Meta;

/// How the generated trampoline holds the item (`layout = ..`, advanced).
///
/// The default, [`Layout::Auto`], is the right choice almost always.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Layout {
    /// [`Layout::Direct`] for a small item, [`Layout::Single`] for a large one
    /// (more than 300 tokens with its `META`).
    Auto,
    /// The item is held once, so the macro's metadata is about the size of one
    /// item, and one call takes three expansions (two through the derive route)
    /// instead of one.
    Single,
    /// One expansion per call; the item is copied into each of the macro's
    /// three output arms.
    Direct,
}

/// The parsed arguments of `#[announce(..)]`.
///
/// Parse it from the attribute's tokens with [`syn::parse2`]; the grammar and
/// the meaning of every option are those of the `#[announce]` attribute
/// (`announce::announce`). Build one in code with [`Options::default`] and
/// the public fields. Turn it back into attribute arguments with
/// [`ToTokens`] (`opts.to_token_stream()`), for example to hand it to
/// [`announce()`](crate::announce).
///
/// An option is given at most once in an attribute: a second `macro_name = ..` is an
/// error. `meta` and the checks may repeat.
///
/// The most useful field for a library is `announce`, the path to the `announce` crate that the
/// generated code uses (see [`Options::announce()`]). Without it the path is `::announce`, which
/// works when the crate being compiled depends on `announce` under that name; a crate that
/// renames the dependency, or a macro crate that re-exports `announce`, sets it.
#[derive(Clone)]
#[non_exhaustive]
pub struct Options {
    /// `macro_name = Name`: name of the emitted macro. Default: the item's name. All
    /// the announcements of one item must give the same name, the item's name where
    /// it is not set: one item has one trampoline.
    pub macro_name: Option<Ident>,
    /// `mock = path`: the item is a stand-in for the item at `path`.
    pub mock: Option<Path>,
    /// `repeater = path`: emit the type-leak table against this repeater module.
    pub repeater: Option<Path>,
    /// type-leak: primitives resolve everywhere (default `true`).
    pub allow_primitive: bool,
    /// type-leak: std prelude names resolve everywhere (default `false`).
    pub allow_std_prelude: bool,
    /// `announce = path`: path to the `announce` crate in generated code. When it
    /// is `None`, [`Options::announce()`] is `::announce`.
    pub announce: Option<Path>,
    /// `emit_item = false`: do not re-emit the item (it is emitted by someone else).
    /// Default `true`. Announcements of one item merge: it is not emitted if any of them says
    /// `false`.
    pub emit_item: bool,
    /// `layout = auto | single | direct`: how the trampoline holds the item.
    /// Default `auto`: by the size of the item (advanced).
    pub layout: Layout,
    /// `docs = true`: keep the doc attributes (`#[doc = ".."]`, so `///` and
    /// `//!` too) in the item that callbacks receive. Default
    /// `false`: they are removed there, which makes the trampoline smaller.
    /// The item that is compiled keeps its docs either way.
    pub docs: bool,
    /// Checks: bare `path` / `path(args)` entries. They run at the definition. The bare names
    /// `mock`, `type_leak` and `attrs` are reserved (see `metas`).
    pub checks: Vec<Check>,
    /// `meta = path(args)`: listed in META like a check, but never invoked. The bare names
    /// `mock`, `type_leak` and `attrs` are the elements that announce writes in META, so they
    /// are an error here and in `checks`: write a path, such as `my_lib::mock`.
    pub metas: Vec<Check>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            macro_name: None,
            mock: None,
            repeater: None,
            allow_primitive: true,
            allow_std_prelude: false,
            announce: None,
            emit_item: true,
            layout: Layout::Auto,
            docs: false,
            checks: Vec::new(),
            metas: Vec::new(),
        }
    }
}

/// The bare names of the elements that announce writes in `META` itself: `mock(..)`,
/// `type_leak(..)` and `attrs(..)`. The readers of `META` (`Entry::mock`, `Entry::type_leak` and
/// `Entry::owned_attrs`) take an element with one of these names, with no path, for announce's own, so a
/// check or `meta` entry of the definer cannot have them.
const RESERVED_META: [&str; 3] = ["mock", "type_leak", META_NAME];

impl Options {
    /// The path to the `announce` crate that the generated code uses.
    ///
    /// `announce = ..` (the `announce` field) if it is given, else `::announce`.
    pub fn announce(&self) -> Path {
        self.announce
            .clone()
            .unwrap_or_else(|| syn::parse_quote!(::announce))
    }

    /// An error at each check or `meta` entry whose path is one of the bare names in
    /// [`RESERVED_META`]. A path with more than one segment, or with a leading `::`, is the
    /// definer's own and is fine.
    ///
    /// [`Options::parse`] calls it, and so does `generate::emit`, for the `Options` that are
    /// built by hand (the fields are public), as `leak::table` does with the `repeater`.
    pub(crate) fn check_reserved(&self) -> Result<()> {
        let mut errors: Option<Error> = None;
        for c in self.checks.iter().chain(&self.metas) {
            let name = match RESERVED_META.iter().find(|n| c.path.is_ident(n)) {
                Some(name) => name,
                None => continue,
            };
            let e = Error::new_spanned(
                &c.path,
                format!(
                    "announce: `{}` is the name of an element that announce writes in META; \
                     use a path, such as `my_lib::{}`",
                    name, name
                ),
            );
            match &mut errors {
                Some(all) => all.combine(e),
                None => errors = Some(e),
            }
        }
        errors.map_or(Ok(()), Err)
    }
}

/// Two announcements of one item disagree on an option that has one value only
/// (see [`Options::merge`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergeConflict {
    /// The name of the option, as written in the attribute. For `macro_name` the
    /// values are the effective trampoline names: the item's name where it is not set.
    pub(crate) option: &'static str,
    /// Its value in the announcement that is merged into.
    pub(crate) target: String,
    /// Its value in the announcement that is merged.
    pub(crate) folder: String,
}

impl MergeConflict {
    pub(crate) fn message(&self) -> String {
        if self.option == "macro_name" {
            return format!(
                "announce: this item is announced twice with different trampoline names (`{}` \
                 and `{}`). One item has one trampoline, so use the same `macro_name` (or none) \
                 in every announcement",
                self.folder, self.target
            );
        }
        format!(
            "announce: this announcement sets `{} = {}`, but another announcement of the same \
             item sets `{} = {}`. The announcements of one item are merged into one trampoline, \
             so they must agree: remove one of them or make them equal",
            self.option, self.folder, self.option, self.target
        )
    }
}

fn tokens_text(t: &dyn ToTokens) -> String {
    t.to_token_stream().to_string()
}

/// The value of an option that has one value only, from two announcements: the one that is set,
/// or the common value; a conflict when both are set and differ.
fn agree<T: ToTokens + Clone>(
    option: &'static str,
    target: &Option<T>,
    folder: &Option<T>,
) -> std::result::Result<Option<T>, MergeConflict> {
    match (target, folder) {
        (Some(a), Some(b)) if tokens_text(a) != tokens_text(b) => Err(MergeConflict {
            option,
            target: tokens_text(a).split_whitespace().collect(),
            folder: tokens_text(b).split_whitespace().collect(),
        }),
        (Some(a), _) => Ok(Some(a.clone())),
        (None, b) => Ok(b.clone()),
    }
}

fn union(target: &[Check], folder: &[Check]) -> Vec<Check> {
    let mut out = target.to_vec();
    for c in folder {
        let text = tokens_text(c);
        if !out.iter().any(|o| tokens_text(o) == text) {
            out.push(c.clone());
        }
    }
    out
}

impl Options {
    /// Drops the checks that are in `done` (the same tokens, as in [`merge`](Self::merge)).
    pub(crate) fn drop_checks(&mut self, done: &[Check]) {
        self.checks
            .retain(|c| !done.iter().any(|d| tokens_text(d) == tokens_text(c)));
    }

    /// The name of the trampoline: `macro_name`, else the name of the item (`item`).
    /// A raw identifier names the same macro as the plain one.
    fn trampoline_name(&self, item: &Ident) -> String {
        use syn::ext::IdentExt;
        self.macro_name.as_ref().unwrap_or(item).unraw().to_string()
    }

    /// The options of two announcements of one item, as one announcement.
    ///
    /// `self` is the announcement that stays (the *target*), `folder` the one that is merged
    /// into it, `item` the name of the item. The result is what the target would be if it had
    /// been written with the options of both.
    ///
    /// | option | result |
    /// |---|---|
    /// | checks, `meta` | the target's, then the folder's that are not in it yet (exact duplicates dropped) |
    /// | `allow_primitive`, `allow_std_prelude`, `docs` | the OR of the two effective values (the default of `allow_primitive` is `true`, so it is `false` only when both say so) |
    /// | `announce` | the target's if set, else the folder's: two paths that both name `announce` do not conflict |
    /// | `macro_name` | the effective names must be equal (`macro_name`, else `item`): an explicit one is kept; different names are a conflict, as one item has one trampoline |
    /// | `mock`, `repeater` | the one that is set; both set and different is a conflict |
    /// | `layout` | the one that is not `auto`; both and different is a conflict |
    /// | `emit_item` | the AND of the two effective values (the default is `true`): `false` if either says `false`; never a conflict |
    ///
    /// The attributes that checks own are not an option: they come from the checks' answers to the
    /// query (the runner carries them).
    pub(crate) fn merge(
        &self,
        folder: &Options,
        item: &Ident,
    ) -> std::result::Result<Options, MergeConflict> {
        let (target_name, folder_name) = (self.trampoline_name(item), folder.trampoline_name(item));
        if target_name != folder_name {
            return Err(MergeConflict {
                option: "macro_name",
                target: target_name,
                folder: folder_name,
            });
        }
        let mut out = self.clone();
        if out.macro_name.is_none() {
            out.macro_name = folder.macro_name.clone();
        }
        out.mock = agree("mock", &self.mock, &folder.mock)?;
        out.repeater = agree("repeater", &self.repeater, &folder.repeater)?;
        if out.layout == Layout::Auto {
            out.layout = folder.layout;
        } else if folder.layout != Layout::Auto && folder.layout != self.layout {
            return Err(MergeConflict {
                option: "layout",
                target: format!("{:?}", self.layout).to_lowercase(),
                folder: format!("{:?}", folder.layout).to_lowercase(),
            });
        }
        // Not a value that is set, but a switch that any announcement can turn off: written
        // `true` is the default, so it cannot be told from not written once the options are
        // printed again (`ToTokens` writes `emit_item = false` only).
        out.emit_item = self.emit_item && folder.emit_item;
        if out.announce.is_none() {
            out.announce = folder.announce.clone();
        }
        out.allow_primitive = self.allow_primitive || folder.allow_primitive;
        out.allow_std_prelude = self.allow_std_prelude || folder.allow_std_prelude;
        out.docs = self.docs || folder.docs;
        out.checks = union(&self.checks, &folder.checks);
        out.metas = union(&self.metas, &folder.metas);
        Ok(out)
    }
}

impl ToTokens for Options {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let mut parts: Vec<TokenStream> = Vec::new();
        if let Some(a) = &self.announce {
            parts.push(quote! { announce = #a });
        }
        if let Some(n) = &self.macro_name {
            parts.push(quote! { macro_name = #n });
        }
        if let Some(m) = &self.mock {
            parts.push(quote! { mock = #m });
        }
        if let Some(r) = &self.repeater {
            parts.push(quote! { repeater = #r });
        }
        if !self.allow_primitive {
            parts.push(quote! { allow_primitive = false });
        }
        if self.allow_std_prelude {
            parts.push(quote! { allow_std_prelude = true });
        }
        if !self.emit_item {
            parts.push(quote! { emit_item = false });
        }
        match self.layout {
            Layout::Auto => {}
            Layout::Single => parts.push(quote! { layout = single }),
            Layout::Direct => parts.push(quote! { layout = direct }),
        }
        if self.docs {
            parts.push(quote! { docs = true });
        }
        for m in &self.metas {
            parts.push(quote! { meta = #m });
        }
        for c in &self.checks {
            parts.push(quote! { #c });
        }
        tokens.extend(quote! { #(#parts),* });
    }
}

/// The options that stand once in an attribute.
const ONCE: [&str; 9] = [
    "announce",
    "macro_name",
    "mock",
    "repeater",
    "emit_item",
    "layout",
    "docs",
    "allow_primitive",
    "allow_std_prelude",
];

/// The options with an error that leaves the intended output unknown (see `Parsed::recovers`):
/// a mock with a path that does not parse cannot be written, a missing repeater would add an
/// error at every relative type, without `emit_item` it is not known whether the item is
/// emitted, and without `macro_name` the trampoline would take the item's name, which may be
/// the name that `macro_name` was given to avoid.
const NO_RECOVERY: [&str; 4] = ["mock", "emit_item", "repeater", "macro_name"];

/// Adds `error` to the errors found so far.
fn push(errors: &mut Option<Error>, error: Error) {
    match errors {
        Some(errors) => errors.combine(error),
        None => *errors = Some(error),
    }
}

/// `error` with `announce: ` in front of the message of each error in it, so that every error of
/// the options names announce, with `label` after it where there is one (the option whose value
/// is wrong). The spans stay. A message that starts with `announce:` is left as it is.
fn announce_error(error: Error, label: Option<&str>) -> Error {
    let mut errors = None;
    for error in error {
        let message = error.to_string();
        let error = if message.starts_with("announce:") {
            error
        } else {
            let message = match label {
                Some(label) => format!("announce: {}: {}", label, message),
                None => format!("announce: {}", message),
            };
            Error::new(error.span(), message)
        };
        push(&mut errors, error);
    }
    errors.expect("an `Error` holds one error at least")
}

/// Skips the tokens of the option at `input`, up to the next `,` (outside groups) or the end.
fn skip_option(input: ParseStream) {
    while !input.is_empty() && !input.peek(Token![,]) {
        if input.parse::<proc_macro2::TokenTree>().is_err() {
            break;
        }
    }
}

/// What the parse of the options keeps besides the options.
#[derive(Default)]
struct State {
    /// The keys of [`ONCE`] read so far, with the text of their values: the same key with the
    /// same value is fine (a macro that adds the option to an attribute may not see that it is
    /// there), with another value it is an error at the second key.
    given: Vec<(String, String)>,
    /// The key of the option being read, from the moment it is known to be one.
    key: Option<String>,
    /// The value of `crate = ..`, which is `announce = ..` renamed, if it is a path.
    renamed: Option<Path>,
}

/// The tokens of the value after `=`, up to the next `,`: its own parse then fails inside it, and
/// the next option is read either way.
fn value_tokens(input: ParseStream) -> Result<TokenStream> {
    let mut value = TokenStream::new();
    while !input.is_empty() && !input.peek(Token![,]) {
        value.extend([input.parse::<proc_macro2::TokenTree>()?]);
    }
    Ok(value)
}

/// Parses one option into `opts`, and stops before the `,` after it. Every error starts with
/// `announce: `, and names the key if it is the value that is wrong.
fn option(input: ParseStream, opts: &mut Options, state: &mut State) -> Result<()> {
    if input.peek(Token![crate]) && input.peek2(Token![=]) {
        let span = input.parse::<Token![crate]>()?.span;
        input.parse::<Token![=]>()?;
        state.renamed = Path::parse_mod_style.parse2(value_tokens(input)?).ok();
        return Err(Error::new(
            span,
            "announce: `crate = ..` is renamed: write `announce = ..`",
        ));
    }
    if !(input.peek(syn::Ident) && input.peek2(Token![=]) && !input.peek2(Token![==])) {
        let check = input
            .parse()
            .map_err(|e| announce_error(e, Some("a check, `path` or `path(args)`")))?;
        opts.checks.push(check);
        return Ok(());
    }
    let key: Ident = input.parse()?;
    input.parse::<Token![=]>()?;
    let name = key.to_string();
    state.key = Some(name.clone());
    let value = value_tokens(input)?;
    if value.is_empty() {
        return Err(Error::new(
            key.span(),
            format!("announce: `{}` needs a value", key),
        ));
    }
    if ONCE.contains(&name.as_str()) {
        let text = value.to_string();
        match state.given.iter().find(|(k, _)| *k == name) {
            Some((_, first)) if *first == text => return Ok(()),
            Some(_) => {
                return Err(Error::new(
                    key.span(),
                    format!("announce: `{}` is given twice, with different values", name),
                ))
            }
            None => state.given.push((name.clone(), text)),
        }
    }
    let label = format!("`{}`", name);
    let named = |e: Error| announce_error(e, Some(&label));
    let bool_value = |value: TokenStream| {
        syn::parse2::<LitBool>(value).map(|b| b.value).map_err(|e| {
            Error::new(
                e.span(),
                format!("announce: `{}` takes `true` or `false`", name),
            )
        })
    };
    match name.as_str() {
        "announce" => opts.announce = Some(Path::parse_mod_style.parse2(value).map_err(named)?),
        "macro_name" => opts.macro_name = Some(syn::parse2(value).map_err(named)?),
        "mock" => opts.mock = Some(Path::parse_mod_style.parse2(value).map_err(named)?),
        "repeater" => {
            let p = Path::parse_mod_style.parse2(value).map_err(named)?;
            crate::leak::check_repeater(&p).map_err(named)?;
            opts.repeater = Some(p);
        }
        "emit_item" => opts.emit_item = bool_value(value)?,
        "layout" => {
            let bad = |span| Error::new(span, "announce: `layout` is `auto`, `single` or `direct`");
            let v: Ident = syn::parse2(value).map_err(|e| bad(e.span()))?;
            opts.layout = match v.to_string().as_str() {
                "auto" => Layout::Auto,
                "single" => Layout::Single,
                "direct" => Layout::Direct,
                _ => return Err(bad(v.span())),
            };
        }
        "docs" => opts.docs = bool_value(value)?,
        "allow_primitive" => opts.allow_primitive = bool_value(value)?,
        "allow_std_prelude" => opts.allow_std_prelude = bool_value(value)?,
        "meta" => opts.metas.push(syn::parse2(value).map_err(named)?),
        _ => {
            return Err(Error::new(
                key.span(),
                format!(
                    "announce: unknown option `{}`; expected one of `macro_name`, `mock`, \
                     `repeater`, `allow_primitive`, `allow_std_prelude`, `announce`, \
                     `emit_item`, `layout`, `docs`, `meta` (a bare path is a check)",
                    key
                ),
            ))
        }
    }
    Ok(())
}

/// The result of reading the options of an attribute without stopping at the first error.
pub(crate) struct Parsed {
    /// The options that were read. An option with an error is not in it, and of a key given twice
    /// with different values the first is. `crate = path` (the old name of `announce = path`)
    /// gives `announce = path` here, if `announce` is not given.
    pub(crate) options: Options,
    /// Every error in the options, as the `Parse` impl of `Options` returns them: none if they
    /// are right.
    pub(crate) error: Option<Error>,
    /// Whether [`options`](Self::options) say what the output is meant to be, so that the item can
    /// be announced with them. It is not when an option `mock`, `emit_item`, `repeater` or `macro_name` has an
    /// error (a key given twice with different values is an error on it too), or a check or a
    /// `meta` entry has a reserved name (`Options::check_reserved`).
    pub(crate) recovers: bool,
}

impl Parsed {
    /// Reads `input`: every option, and the errors of the ones that cannot be read, after each of
    /// which the parse goes on at the next option.
    pub(crate) fn read(input: ParseStream) -> Parsed {
        let mut opts = Options::default();
        let mut state = State::default();
        let mut errors = None;
        let mut recovers = true;
        while !input.is_empty() {
            state.key = None;
            if let Err(e) = option(input, &mut opts, &mut state) {
                if let Some(key) = &state.key {
                    recovers &= !NO_RECOVERY.contains(&key.as_str());
                }
                push(&mut errors, e);
                skip_option(input);
            }
            if input.is_empty() {
                break;
            }
            if let Err(e) = input.parse::<Token![,]>() {
                push(&mut errors, announce_error(e, None));
                skip_option(input);
                // Stops before the `,` or at the end.
                if input.parse::<Token![,]>().is_err() {
                    break;
                }
            }
        }
        if let Err(e) = opts.check_reserved() {
            recovers = false;
            push(&mut errors, e);
        }
        // The user meant `announce = path`: the error says so, and the generated code uses it.
        let announce_given = state.given.iter().any(|(key, _)| key == "announce");
        if let (Some(path), false) = (state.renamed, announce_given) {
            opts.announce = Some(path);
        }
        Parsed {
            options: opts,
            error: errors,
            recovers,
        }
    }

    /// [`Parsed::read`] of the tokens of an attribute.
    pub(crate) fn of(attr: TokenStream) -> Parsed {
        // `read` fails never, and takes every token: the error is for the type only.
        (|input: ParseStream| Ok(Parsed::read(input)))
            .parse2(attr)
            .unwrap_or_else(|error| Parsed {
                options: Options::default(),
                error: Some(announce_error(error, None)),
                recovers: false,
            })
    }
}

/// Every error in the options is reported at once: after one, the parse goes on at the next
/// option. Every error starts with `announce: `.
impl Parse for Options {
    fn parse(input: ParseStream) -> Result<Self> {
        let Parsed { options, error, .. } = Parsed::read(input);
        match error {
            Some(error) => Err(error),
            None => Ok(options),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{norm, ts};

    fn opts(src: &str) -> Options {
        syn::parse2(src.parse().unwrap()).unwrap_or_else(|e| panic!("{}: {}", src, e))
    }

    fn text(o: &Options) -> String {
        o.to_token_stream().to_string().split_whitespace().collect()
    }

    fn ident(name: &str) -> Ident {
        syn::parse_str(name).unwrap()
    }

    fn merged(target: &str, folder: &str) -> String {
        merged_on("S", target, folder)
    }

    fn merged_on(item: &str, target: &str, folder: &str) -> String {
        text(&opts(target).merge(&opts(folder), &ident(item)).unwrap())
    }

    fn conflict(target: &str, folder: &str) -> MergeConflict {
        conflict_on("S", target, folder)
    }

    fn conflict_on(item: &str, target: &str, folder: &str) -> MergeConflict {
        opts(target)
            .merge(&opts(folder), &ident(item))
            .err()
            .unwrap()
    }

    #[test]
    fn lists_are_a_union_that_keeps_the_order() {
        assert_eq!(
            merged("a::c1, meta = a::m", "b::c2(x), meta = b::m"),
            "meta=a::m,meta=b::m,a::c1,b::c2(x)"
        );
        assert_eq!(merged("meta = a::m", "meta = b::m"), "meta=a::m,meta=b::m");
        assert_eq!(merged("meta = b::m", "meta = a::m"), "meta=b::m,meta=a::m");
    }

    #[test]
    fn exact_duplicates_are_dropped() {
        assert_eq!(
            merged(
                "a::c(1), meta = m::x",
                "a::c(1), a::c(2), meta = m::x, meta = m::y"
            ),
            "meta=m::x,meta=m::y,a::c(1),a::c(2)"
        );
        assert_eq!(merged("a::c", "meta = a::c"), "meta=a::c,a::c");
        let o = "macro_name = N, meta = m::x, a::c(1)";
        assert_eq!(merged(o, o), text(&opts(o)));
        assert_eq!(merged("", ""), "");
    }

    #[test]
    fn booleans_are_the_or_of_the_effective_values() {
        assert_eq!(merged("allow_primitive = false", ""), "");
        assert_eq!(merged("", "allow_primitive = false"), "");
        assert_eq!(
            merged("allow_primitive = false", "allow_primitive = true"),
            ""
        );
        assert_eq!(
            merged("allow_primitive = false", "allow_primitive = false"),
            "allow_primitive=false"
        );
        assert_eq!(
            merged("allow_std_prelude = true", ""),
            "allow_std_prelude=true"
        );
        assert_eq!(
            merged("", "allow_std_prelude = true"),
            "allow_std_prelude=true"
        );
        assert_eq!(merged("allow_std_prelude = false", ""), "");
        assert_eq!(merged("docs = true", "docs = false"), "docs=true");
        assert_eq!(merged("docs = false", "docs = true"), "docs=true");
    }

    #[test]
    fn announce_is_the_targets_else_the_folders() {
        assert_eq!(
            merged("announce = ::a::announce", "announce = ::b::announce"),
            "announce=::a::announce"
        );
        assert_eq!(
            merged("", "announce = ::b::announce"),
            "announce=::b::announce"
        );
        assert_eq!(
            merged("announce = ::a::announce", ""),
            "announce=::a::announce"
        );
    }

    #[test]
    fn single_valued_options_agree_or_conflict() {
        for (opt, a, b) in [
            ("mock", "x::A", "x::B"),
            ("repeater", "crate::A", "crate::B"),
            ("layout", "single", "direct"),
        ] {
            let (ta, tb) = (format!("{} = {}", opt, a), format!("{} = {}", opt, b));
            let c = conflict(&ta, &tb);
            assert_eq!(c.option, opt);
            assert_eq!((c.target.as_str(), c.folder.as_str()), (a, b), "{}", opt);
            assert!(c.message().contains(opt), "{}", c.message());
            assert_eq!(merged(&ta, &ta), text(&opts(&ta)));
            assert_eq!(merged(&ta, ""), text(&opts(&ta)), "{}", opt);
            assert_eq!(merged("", &tb), text(&opts(&tb)), "{}", opt);
        }
    }

    #[test]
    fn trampoline_names_must_be_equal() {
        assert_eq!(merged("macro_name = A", "macro_name = A"), "macro_name=A");
        let c = conflict("macro_name = A", "macro_name = B");
        assert_eq!(c.option, "macro_name");
        assert_eq!((c.target.as_str(), c.folder.as_str()), ("A", "B"));
        // Unset is the name of the item: `S` here.
        assert_eq!(merged("", ""), "");
        let c = conflict("macro_name = B", "");
        assert_eq!((c.target.as_str(), c.folder.as_str()), ("B", "S"));
        let c = conflict("", "macro_name = B");
        assert_eq!((c.target.as_str(), c.folder.as_str()), ("S", "B"));
        // Set to the name of the item, and unset, are the same name; the explicit one stays.
        assert_eq!(merged("macro_name = S", ""), "macro_name=S");
        assert_eq!(merged("", "macro_name = S"), "macro_name=S");
        assert_eq!(merged("macro_name = S", "macro_name = S"), "macro_name=S");
        assert_eq!(merged_on("A", "macro_name = A", ""), "macro_name=A");
        assert_eq!(merged_on("A", "", "macro_name = A"), "macro_name=A");
        assert_eq!(conflict_on("A", "macro_name = S", "").option, "macro_name");
        // A raw identifier is the same macro name.
        assert_eq!(merged("macro_name = r#S", ""), "macro_name=r#S");
        assert_eq!(
            merged("macro_name = r#A", "macro_name = A"),
            "macro_name=r#A"
        );
        assert_eq!(merged_on("r#S", "macro_name = S", ""), "macro_name=S");
    }

    #[test]
    fn the_trampoline_name_conflict_says_what_to_do() {
        let m = conflict("", "macro_name = ParseAlt").message();
        assert!(
            m.contains("announced twice with different trampoline names (`ParseAlt` and `S`)"),
            "{}",
            m
        );
        assert!(m.contains("one trampoline"), "{}", m);
        assert!(
            m.contains("use the same `macro_name` (or none) in every announcement"),
            "{}",
            m
        );
        let m = conflict("macro_name = Parse", "macro_name = ParseAlt").message();
        assert!(m.contains("(`ParseAlt` and `Parse`)"), "{}", m);
    }

    #[test]
    fn layout_auto_is_not_a_value() {
        assert_eq!(merged("layout = auto", "layout = single"), "layout=single");
        assert_eq!(merged("layout = direct", "layout = auto"), "layout=direct");
        assert_eq!(
            merged("layout = single", "layout = single"),
            "layout=single"
        );
    }

    #[test]
    fn emit_item_is_false_if_any_announcement_says_so() {
        for (target, folder, want) in [
            ("", "", ""),
            ("", "emit_item = false", "emit_item=false"),
            ("emit_item = false", "", "emit_item=false"),
            ("emit_item = true", "", ""),
            ("", "emit_item = true", ""),
            ("emit_item = true", "emit_item = true", ""),
            ("emit_item = false", "emit_item = false", "emit_item=false"),
            ("emit_item = true", "emit_item = false", "emit_item=false"),
            ("emit_item = false", "emit_item = true", "emit_item=false"),
        ] {
            assert_eq!(merged(target, folder), want, "{} + {}", target, folder);
        }
        // Merged again, as the runner does: the printed options have lost a written `true`.
        let once = opts("emit_item = true")
            .merge(&opts("meta = m::x"), &ident("S"))
            .unwrap();
        let reread: Options = syn::parse2(once.to_token_stream()).unwrap();
        assert_eq!(
            text(
                &reread
                    .merge(&opts("emit_item = false"), &ident("S"))
                    .unwrap()
            ),
            "emit_item=false,meta=m::x"
        );
        let built = Options {
            emit_item: false,
            ..Options::default()
        };
        let s = ident("S");
        assert_eq!(
            text(&opts("").merge(&built, &s).unwrap()),
            "emit_item=false"
        );
        assert_eq!(
            text(&built.merge(&opts(""), &s).unwrap()),
            "emit_item=false"
        );
        assert_eq!(
            text(&built.merge(&opts("emit_item = true"), &s).unwrap()),
            "emit_item=false"
        );
        assert_eq!(
            text(&opts("emit_item = true").merge(&built, &s).unwrap()),
            "emit_item=false"
        );
    }

    #[test]
    fn mock_paths_are_compared_as_tokens() {
        assert_eq!(merged("mock = a::B", "mock = a::B"), "mock=a::B");
        assert!(opts("mock = a::B")
            .merge(&opts("mock = ::a::B"), &ident("S"))
            .is_err());
    }

    #[test]
    fn the_merge_prints_back_as_options_the_target_can_parse() {
        let m = opts(
            "announce = ::a::announce, macro_name = N, allow_std_prelude = true, meta = m::x(1), a::c",
        )
        .merge(
            &opts("docs = true, layout = single, meta = m::y, b::c(2), a::c"),
            &ident("N"),
        )
        .unwrap();
        let printed = m.to_token_stream();
        let again: Options = syn::parse2(printed.clone()).unwrap();
        assert_eq!(text(&again), text(&m));
        assert_eq!(
            text(&m),
            "announce=::a::announce,macro_name=N,allow_std_prelude=true,layout=single,docs=true,\
             meta=m::x(1),meta=m::y,a::c,b::c(2)"
        );
    }

    #[test]
    fn the_merge_is_pure() {
        let (a, b) = (opts("meta = a::x"), opts("meta = b::x"));
        let _ = a.merge(&b, &ident("S")).unwrap();
        assert_eq!(text(&a), "meta=a::x");
        assert_eq!(text(&b), "meta=b::x");
    }

    #[test]
    fn options_round_trip() {
        let src = "announce = ::l::announce, macro_name = N, mock = a::B, repeater = crate::R, \
                   allow_primitive = false, allow_std_prelude = true, emit_item = false, \
                   layout = single, docs = true, meta = m::info(1, 2), meta = m::bare, \
                   c::check(x), c::bare";
        let opts: Options = syn::parse2(ts(src)).unwrap();
        let printed = opts.to_token_stream();
        let again: Options = syn::parse2(printed.clone()).unwrap();
        assert_eq!(norm(&printed), norm(&again.to_token_stream()));
        assert_eq!(
            norm(&printed),
            "announce=::l::announce,macro_name=N,mock=a::B,repeater=crate::R,\
             allow_primitive=false,allow_std_prelude=true,emit_item=false,layout=single,docs=true,\
             meta=m::info(1,2),meta=m::bare,c::check(x),c::bare"
        );
        for (src, want) in [("layout = auto", ""), ("layout = direct", "layout=direct")] {
            let o: Options = syn::parse2(ts(src)).unwrap();
            assert_eq!(norm(&o.to_token_stream()), want);
        }
        let e = syn::parse2::<Options>(ts("layout = fast")).err().unwrap();
        assert!(
            e.to_string().contains("`auto`, `single` or `direct`"),
            "{}",
            e
        );
    }

    fn parse_error(src: &str) -> String {
        syn::parse2::<Options>(src.parse().unwrap())
            .err()
            .unwrap_or_else(|| panic!("{}: parsed", src))
            .to_string()
    }

    /// Every error of `src`, in order.
    fn parse_errors(src: &str) -> Vec<String> {
        syn::parse2::<Options>(src.parse().unwrap())
            .err()
            .unwrap_or_else(|| panic!("{}: parsed", src))
            .into_iter()
            .map(|e| e.to_string())
            .collect()
    }

    #[test]
    fn a_key_given_twice_with_different_values_is_an_error() {
        // The span of the error is the second key: `tests/ui_options.rs` checks it, as the span
        // of a `proc_macro2` token has no position here.
        for (src, key) in [
            ("macro_name = A, macro_name = B", "macro_name"),
            ("macro_name = A, docs = true, macro_name = B", "macro_name"),
            ("mock = a::A, mock = a::B", "mock"),
            ("repeater = crate::R, repeater = crate::S", "repeater"),
            ("emit_item = false, emit_item = true", "emit_item"),
            ("emit_item = true, emit_item = false", "emit_item"),
            ("layout = single, layout = direct", "layout"),
            ("docs = true, docs = false", "docs"),
            (
                "allow_primitive = false, allow_primitive = true",
                "allow_primitive",
            ),
            (
                "allow_std_prelude = true, allow_std_prelude = false",
                "allow_std_prelude",
            ),
            (
                "announce = ::a::announce, announce = ::b::announce",
                "announce",
            ),
        ] {
            assert_eq!(
                parse_error(src),
                format!("announce: `{}` is given twice, with different values", key),
                "{}",
                src
            );
        }
        // The second value is not read: only the error that it is given twice.
        assert_eq!(
            parse_errors("layout = single, layout = fast"),
            ["announce: `layout` is given twice, with different values"]
        );
    }

    #[test]
    fn a_key_given_twice_with_the_same_value_is_one() {
        // A macro that adds an option may not see that it is there already.
        let o = opts("announce = ::a::announce, meta = m::x, a::c, announce = ::a::announce");
        assert_eq!(text(&o), "announce=::a::announce,meta=m::x,a::c");
        let o = opts("macro_name = A, macro_name = A, emit_item = false, emit_item = false");
        assert_eq!(text(&o), "macro_name=A,emit_item=false");
    }

    #[test]
    fn every_error_of_the_options_is_reported_at_once() {
        assert_eq!(
            parse_errors("bogus = 1, layout = fast, docs = maybe, a::c x, macro_name = A"),
            [
                "announce: unknown option `bogus`; expected one of `macro_name`, `mock`, \
                 `repeater`, `allow_primitive`, `allow_std_prelude`, `announce`, `emit_item`, \
                 `layout`, `docs`, `meta` (a bare path is a check)",
                "announce: `layout` is `auto`, `single` or `direct`",
                "announce: `docs` takes `true` or `false`",
                "announce: expected `,`",
            ]
        );
        // A macro that adds `announce = ..` to an attribute that has it: the real error is the
        // one reported.
        assert_eq!(
            parse_errors("announce = ::c::announce, announce = ::c::announce, bogus = 1").len(),
            1
        );
        assert!(
            parse_errors("announce = ::c::announce, announce = ::c::announce, bogus = 1")[0]
                .starts_with("announce: unknown option `bogus`")
        );
        assert_eq!(
            parse_errors("docs = , emit_item = true"),
            ["announce: `docs` needs a value"]
        );
    }

    #[test]
    fn an_error_in_a_value_names_its_option() {
        for key in ["docs", "emit_item", "allow_primitive", "allow_std_prelude"] {
            for value in ["maybe", "1", "\"true\"", "true false", "yes no"] {
                assert_eq!(
                    parse_errors(&format!("{} = {}", key, value)),
                    [format!("announce: `{}` takes `true` or `false`", key)],
                    "{} = {}",
                    key,
                    value
                );
            }
        }
        for value in ["fast", "1", "single direct"] {
            assert_eq!(
                parse_errors(&format!("layout = {}", value)),
                ["announce: `layout` is `auto`, `single` or `direct`"],
                "layout = {}",
                value
            );
        }
        for (src, want) in [
            (
                "macro_name = 1",
                "announce: `macro_name`: expected identifier",
            ),
            (
                "macro_name = a b",
                "announce: `macro_name`: unexpected token",
            ),
            ("mock = 1", "announce: `mock`: expected identifier"),
            ("mock = a::B c", "announce: `mock`: unexpected token"),
            ("announce = 1", "announce: `announce`: expected identifier"),
            ("repeater = 1", "announce: `repeater`: expected identifier"),
            ("meta = 1", "announce: `meta`: expected identifier"),
            (
                "1",
                "announce: a check, `path` or `path(args)`: expected identifier",
            ),
            ("a::c(1) b::c", "announce: expected `,`"),
        ] {
            assert_eq!(parse_errors(src), [want], "{}", src);
        }
        // The error of `check_repeater` names announce already, and is not prefixed twice.
        let errors = parse_errors("repeater = ::other::__repeater");
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0].starts_with("announce: `repeater` must be a module of this crate"),
            "{}",
            errors[0]
        );
    }

    #[test]
    fn the_errors_of_the_options_keep_their_spans_and_their_number() {
        // `syn` may return several errors from one parse: each is wrapped on its own, at its own
        // span (`Error::new` of the `span` of the old one), and an error that says `announce:`
        // already is left as it is.
        let many = {
            let mut e = Error::new(proc_macro2::Span::call_site(), "first");
            e.combine(Error::new(
                proc_macro2::Span::call_site(),
                "announce: second",
            ));
            e.combine(Error::new(proc_macro2::Span::call_site(), "third"));
            e
        };
        let messages: Vec<String> = announce_error(many.clone(), Some("`k`"))
            .into_iter()
            .map(|e| e.to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "announce: `k`: first",
                "announce: second",
                "announce: `k`: third"
            ]
        );
        let messages: Vec<String> = announce_error(many, None)
            .into_iter()
            .map(|e| e.to_string())
            .collect();
        assert_eq!(
            messages,
            ["announce: first", "announce: second", "announce: third"]
        );
    }

    fn partial(src: &str) -> Parsed {
        Parsed::of(ts(src))
    }

    #[test]
    fn the_options_that_could_be_read_are_kept_beside_the_errors() {
        let p = partial("docs = true, bogus = 1, layout = single, a::c, layout = 1, meta = m::x");
        assert_eq!(text(&p.options), "layout=single,docs=true,meta=m::x,a::c");
        assert_eq!(
            p.error.unwrap().into_iter().count(),
            2,
            "`bogus` and `layout = 1`"
        );
        assert!(p.recovers);
        // No error: the options of `parse`, and no error to report.
        let p = partial("docs = true, a::c");
        assert!(p.error.is_none() && p.recovers);
        assert_eq!(text(&p.options), "docs=true,a::c");
        // A key given twice with different values keeps the first.
        let p = partial("docs = true, docs = false, layout = single, layout = direct");
        assert_eq!(text(&p.options), "layout=single,docs=true");
        assert_eq!(p.error.unwrap().into_iter().count(), 2);
        assert!(p.recovers);
        // `parse` is the same errors, and no options.
        assert_eq!(
            parse_errors("docs = true, bogus = 1, layout = fast").len(),
            2
        );
    }

    #[test]
    fn crate_gives_announce_to_the_options_that_are_kept() {
        for (src, announce) in [
            ("crate = ::a::announce", Some("::a::announce")),
            (
                "docs = true, crate = crate::spy, layout = single",
                Some("crate::spy"),
            ),
            // `announce` is given: it wins, whichever comes first.
            ("crate = ::a, announce = ::b", Some("::b")),
            ("announce = ::b, crate = ::a", Some("::b")),
            ("announce = ::b, announce = ::b, crate = ::a", Some("::b")),
            // What is no path is no `announce`.
            ("crate = 1", None),
            ("crate = a b", None),
            ("crate = ::a<u8>", None),
            ("crate = ", None),
        ] {
            let p = partial(src);
            let error = p.error.unwrap_or_else(|| panic!("{}: no error", src));
            assert!(
                error
                    .into_iter()
                    .next()
                    .unwrap()
                    .to_string()
                    .starts_with("announce: `crate = ..` is renamed"),
                "{}",
                src
            );
            assert!(p.recovers, "{}", src);
            assert_eq!(
                p.options
                    .announce
                    .as_ref()
                    .map(|p| norm(&p.to_token_stream())),
                announce.map(str::to_string),
                "{}",
                src
            );
        }
    }

    #[test]
    fn an_error_in_mock_emit_item_repeater_macro_name_or_a_reserved_name_does_not_recover() {
        for src in [
            "mock = 1",
            "mock = a::B c",
            "mock =",
            "mock = a::A, mock = a::B",
            "emit_item = maybe",
            "emit_item = false, emit_item = true",
            "repeater = ::other::__repeater",
            "repeater = 1",
            "repeater = crate::A, repeater = crate::B",
            "macro_name = 1",
            "macro_name = A, macro_name = B",
            "bogus = 1, mock = 1",
            "mock",
            "meta = type_leak(1)",
            "my_lib::ok, attrs",
            "crate = ::a, mock = 1",
        ] {
            assert!(!partial(src).recovers, "{}", src);
        }
        // The first value of a key given twice is kept, and the key is lost if it is one of these.
        let p = partial("mock = a::A, mock = a::B, docs = true");
        assert_eq!(text(&p.options), "mock=a::A,docs=true");
        // Another key: the error does not matter to the output.
        for src in [
            "announce = 1",
            "layout = fast",
            "docs = maybe",
            "allow_primitive = maybe",
            "meta = 1",
            "1",
            "bogus = 1",
            "a::c x",
            "crate = ::a",
            "docs = true, docs = false",
            "layout = single, layout = direct",
        ] {
            let p = partial(src);
            assert!(p.error.is_some() && p.recovers, "{}", src);
        }
    }

    #[test]
    fn crate_is_the_old_name_of_announce() {
        // A `crate::` path is no key.
        for src in [
            "crate = ::a::announce",
            "macro_name = N, crate = ::a::announce, docs = true",
            "crate = crate::spy",
        ] {
            assert_eq!(
                refused(src),
                ["announce: `crate = ..` is renamed: write `announce = ..`"],
                "{}",
                src
            );
        }
        assert!(syn::parse2::<Options>(ts("repeater = crate::R, crate::check")).is_ok());
    }

    #[test]
    fn the_path_to_announce_is_the_option_else_the_facade() {
        assert_eq!(
            norm(&Options::default().announce().to_token_stream()),
            "::announce"
        );
        assert_eq!(
            norm(&opts("docs = true").announce().to_token_stream()),
            "::announce"
        );
        assert_eq!(
            norm(&opts("announce = ::ann").announce().to_token_stream()),
            "::ann"
        );
        let built = Options {
            announce: Some(syn::parse_quote!(crate::spy)),
            ..Options::default()
        };
        assert_eq!(norm(&built.announce().to_token_stream()), "crate::spy");
    }

    #[test]
    fn meta_and_checks_may_repeat_in_one_attribute() {
        assert_eq!(
            text(&opts(
                "meta = a::m, meta = b::m, meta = a::m, a::c, a::c(1), a::c"
            )),
            "meta=a::m,meta=b::m,meta=a::m,a::c,a::c(1),a::c"
        );
        let all = "announce = ::l::announce, macro_name = N, mock = a::B, repeater = crate::R, \
                   allow_primitive = false, allow_std_prelude = true, emit_item = false, \
                   layout = single, docs = true";
        assert!(syn::parse2::<Options>(all.parse().unwrap()).is_ok());
    }

    #[test]
    fn a_key_given_once_in_each_of_two_attributes_is_merged() {
        // The same key in two announcements is the business of `merge`, not an error of the
        // parse.
        assert_eq!(merged("macro_name = S", "macro_name = S"), "macro_name=S");
        assert_eq!(merged("mock = a::A", "mock = a::A"), "mock=a::A");
        assert_eq!(
            merged("layout = single", "layout = single"),
            "layout=single"
        );
        assert_eq!(merged("docs = true", "docs = false"), "docs=true");
        assert_eq!(
            merged("emit_item = true", "emit_item = false"),
            "emit_item=false"
        );
        assert_eq!(
            merged("emit_item = false", "emit_item = true"),
            "emit_item=false"
        );
        assert_eq!(conflict("mock = a::A", "mock = a::B").option, "mock");
        assert_eq!(
            conflict("layout = single", "layout = direct").option,
            "layout"
        );
        assert_eq!(
            conflict("macro_name = A", "macro_name = B").option,
            "macro_name"
        );
    }

    #[test]
    fn default_options_print_nothing() {
        assert!(Options::default().to_token_stream().is_empty());
    }

    fn refused(src: &str) -> Vec<String> {
        let e = syn::parse2::<Options>(ts(src))
            .err()
            .unwrap_or_else(|| panic!("{}: parsed", src));
        e.into_iter().map(|e| e.to_string()).collect()
    }

    fn reserved_message(name: &str) -> String {
        format!(
            "announce: `{0}` is the name of an element that announce writes in META; use a \
             path, such as `my_lib::{0}`",
            name
        )
    }

    #[test]
    fn the_names_of_the_elements_of_announce_are_no_check_and_no_meta_entry() {
        for name in ["mock", "type_leak", "attrs"] {
            for src in [
                format!("meta = {}(x)", name),
                format!("meta = {}", name),
                format!("{}(x)", name),
                name.to_string(),
                format!(
                    "announce = ::l::announce, my_lib::check, meta = {}(x), docs = true",
                    name
                ),
                format!("meta = my_lib::info, {}", name),
            ] {
                assert_eq!(refused(&src), [reserved_message(name)], "{}", src);
            }
        }
    }

    #[test]
    fn every_reserved_name_is_reported_at_once() {
        // The checks first, then the `meta` entries.
        assert_eq!(
            refused(
                "meta = mock(my_lib::Thing), my_lib::ok, attrs, \
                 meta = type_leak(v1), meta = my_lib::info"
            ),
            [
                reserved_message("attrs"),
                reserved_message("mock"),
                reserved_message("type_leak"),
            ]
        );
    }

    #[test]
    fn a_path_is_not_the_name_of_an_element_of_announce() {
        for src in [
            "meta = my_lib::mock(x), my_lib::type_leak(y), my_lib::attrs",
            "meta = my_lib::attrs",
            "meta = ::mock(x), ::type_leak, ::attrs(y)",
            "meta = self::mock, crate::type_leak(1), super::attrs",
            "meta = mocks, type_leak_, attr, Mock, r#mock(x)",
            "mock = a::B, repeater = crate::__repeater",
        ] {
            let o = opts(src);
            assert_eq!(norm(&o.to_token_stream()), src.replace(' ', ""), "{}", src);
        }
    }

    #[test]
    fn options_built_by_hand_are_checked_by_check_reserved() {
        let built = |name: &str| Check {
            path: syn::parse_str(name).unwrap(),
            args: Some(ts("x")),
        };
        for name in ["mock", "type_leak", "attrs"] {
            let as_meta = Options {
                metas: vec![built(name)],
                ..Options::default()
            };
            let as_check = Options {
                checks: vec![built(name)],
                ..Options::default()
            };
            for o in [as_meta, as_check] {
                let e = o.check_reserved().unwrap_err();
                assert_eq!(e.to_string(), reserved_message(name));
            }
            let path = Options {
                metas: vec![built(&format!("my_lib::{}", name))],
                checks: vec![built(&format!("my_lib::{}", name))],
                ..Options::default()
            };
            assert!(path.check_reserved().is_ok(), "{}", name);
        }
        assert!(Options::default().check_reserved().is_ok());
    }
}
