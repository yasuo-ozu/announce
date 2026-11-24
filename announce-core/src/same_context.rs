//! `announce::same_context!`: a callback for the chain of a trampoline call that requires the
//! call to be in the module of the items it passes on, where the errors of type-leak of a
//! definition with a `repeater` can be accepted.
//!
//! A definition with a `repeater` and errors in the `referrer` of its `type_leak(..)` META has
//! parts that a callback copies as written (a relative trait path in a bound, a relative value
//! path, ..). They resolve in the item's module only, where the definer also put the marker
//! (`generate::here_marker`) that only that module sees. For each such entry [`same_context`]
//!
//! - emits one check for each distinct error, a `const _` item that compiles where the marker is
//!   in scope and fails elsewhere, worded from the error and underlining its part of the
//!   definition, and
//! - accepts the errors in the entry it forwards: `Referrer::assume` with a rule that vouches for
//!   everything, so that the next callback's `Entry::item_resolved` copies those parts as
//!   written, instead of failing. The same rule removes the entries that need no `Self`: the
//!   copy is in the module of the item, so it writes them as the item does.
//!
//! An entry without a `type_leak(..)`, or without errors in it, passes through unchanged.

use crate::format::{is_expression_position, Entry, Input, TypeLeak};
use proc_macro2::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::parse::{ParseStream, Parser};
use syn::{LitStr, Path, Result, Token};
use template_quote::{quote, ToTokens};
use type_leak::{Assumption, ErrorItem, Place, Referrer};

/// The body of `announce::same_context!`, the only public face of this module: for each entry
/// whose `type_leak(..)` has errors it emits their checks and forwards the entry with the errors
/// accepted, then calls the next element of the list. `input` is `KRATE, INPUT`, the path of the
/// `announce` crate and the callback input ([`Input`]). An error comes back as a
/// `compile_error!`; see [`try_same_context`] for a [`syn::Error`]. Not part of the API.
///
/// ```
/// # use announce_core as announce;
/// use announce::same_context;
///
/// // `T: Base` is a relative trait path: an error of type-leak in the table of `S`. Here the
/// // table is the one that a definition with a `repeater` has.
/// # let mut leaker = type_leak::Leaker::new();
/// # let item: syn::ItemStruct = syn::parse_quote! { struct S<T: Base>(T); };
/// # let context = leaker.intern_struct(&item);
/// # let projection = type_leak::Projection::new(syn::parse_quote!(crate::__repeater), 7);
/// # let meta = announce::format::TypeLeak::new(projection, context, leaker.into_referrer()).meta();
/// let input: proc_macro2::TokenStream = syn::parse_quote! {
///     ::announce, [sc!, cb!] a::S! => [#meta] { struct S<T: Base>(T); }
/// };
/// let out = same_context(input).to_string();
/// // The check, then the next element, which gets the table without the error.
/// assert!(out.starts_with("const _ : () ="), "{}", out);
/// assert!(out.contains("InModuleOf_S") && out.contains("cb !"), "{}", out);
/// # let rest = out.split_once("cb !").unwrap().1;
/// # let table = rest.split_once("type_leak (").unwrap().1;
/// # assert!(!table.contains('@'), "{}", rest);
/// ```
#[doc(hidden)]
pub fn same_context(input: TokenStream) -> TokenStream {
    try_same_context(input).unwrap_or_else(|e| e.to_compile_error())
}

/// [`same_context()`] with the error returned as a [`syn::Error`]. Not part of the API.
#[doc(hidden)]
pub fn try_same_context(input: TokenStream) -> Result<TokenStream> {
    let (krate, mut input) = (|input: ParseStream| -> Result<(Path, Input)> {
        let krate: Path = input.call(Path::parse_mod_style)?;
        input.parse::<Token![,]>()?;
        Ok((krate, input.parse()?))
    })
    .parse2(input)?;
    let mut out = TokenStream::new();
    // In the order of the definitions, the oldest entry first.
    for entry in input.entries.iter_mut().rev() {
        let table = match entry.type_leak()? {
            Some(table) if !table.referrer.errors().is_empty() => table,
            _ => continue,
        };
        let call = Call::new(entry, &table);
        for error in distinct(table.referrer.errors()) {
            out.extend(call.check(&krate, error));
        }
        accept_errors(entry, table.referrer);
    }
    out.extend(input.forward());
    // In expression position the checks are statements of a block.
    if input.options.as_ref().map_or(false, is_expression_position) {
        return Ok(quote! { { #out } });
    }
    Ok(out)
}

/// The errors that get a check of their own: the first of those with the same headline and
/// reason, in order (`Base` in two bounds is one error).
fn distinct(errors: &[ErrorItem]) -> Vec<&ErrorItem> {
    let mut distinct: Vec<&ErrorItem> = Vec::new();
    for error in errors {
        if !distinct
            .iter()
            .any(|e| (&e.message, e.reason) == (&error.message, error.reason))
        {
            distinct.push(error);
        }
    }
    distinct
}

/// Accepts every error of `referrer` with `Referrer::assume` and a rule that vouches for all, in
/// the entry's `type_leak(..)`: the next callback's `Entry::item_resolved` copies those parts as
/// written. The call is in the module of the item, where the item's own names resolve. `assume`
/// removes the entries that need no `Self` too: the copy writes them as the item does, so they
/// need no impl. Only `referrer = [..]` is rewritten; the other keys stay as the definer wrote
/// them.
fn accept_errors(entry: &mut Entry, referrer: Referrer) {
    let accepted = referrer
        .assume(|_: &Assumption, _: Place| true)
        .to_token_stream();
    let table = entry.meta.iter_mut().find(|m| m.path.is_ident("type_leak"));
    if let Some(args) = table.and_then(|m| m.args.as_mut()) {
        *args = with_referrer(args.clone(), &accepted);
    }
}

/// `args` of a `type_leak(..)` with the content of `referrer = [..]` replaced by `referrer`.
fn with_referrer(args: TokenStream, referrer: &TokenStream) -> TokenStream {
    let tokens: Vec<TokenTree> = args.into_iter().collect();
    let mut out = TokenStream::new();
    let mut at = 0;
    while at < tokens.len() {
        match (&tokens[at], tokens.get(at + 1), tokens.get(at + 2)) {
            (TokenTree::Ident(key), Some(TokenTree::Punct(eq)), Some(TokenTree::Group(list)))
                if key == "referrer"
                    && eq.as_char() == '='
                    && list.delimiter() == Delimiter::Bracket =>
            {
                let mut list = Group::new(Delimiter::Bracket, referrer.clone());
                list.set_span(tokens[at + 2].span());
                out.extend(vec![
                    tokens[at].clone(),
                    tokens[at + 1].clone(),
                    TokenTree::Group(list),
                ]);
                at += 3;
            }
            (token, _, _) => {
                out.extend(Some(token.clone()));
                at += 1;
            }
        }
    }
    out
}

/// The call of the trampoline whose entry is checked, and the `id` of its table.
struct Call {
    /// The path the caller wrote, without the `!`: its last segment carries the call's span.
    path: Path,
    /// The `id` of the `type_leak(..)`: the `R` of the marker next to the item.
    id: u64,
}

impl Call {
    fn new(entry: &Entry, table: &TypeLeak) -> Self {
        Call {
            path: entry.key.path(),
            id: table.projection.id,
        }
    }

    /// The path as the texts show it (`a::b::Item`), and its module's (`a::b`) when it has one. A
    /// leading `$crate` is left out: a proc macro cannot tell which crate it names.
    fn texts(&self) -> (String, Option<String>) {
        let mut segments: Vec<String> = Vec::new();
        for segment in &self.path.segments {
            segments.push(segment.ident.to_string());
        }
        if segments.first().map_or(false, |s| s == "$crate") {
            segments.remove(0);
        }
        let lead = if self.path.leading_colon.is_some() {
            "::"
        } else {
            ""
        };
        let join = |s: &[String]| format!("{}{}", lead, s.join("::"));
        let module = (segments.len() >= 2).then(|| join(&segments[..segments.len() - 1]));
        (join(&segments), module)
    }

    /// The headline, the label and the notes of the check's error for `error`: type-leak's
    /// message, notes and help, and the way in. They are all notes, as `on_unimplemented` has no
    /// help.
    fn texts_of(&self, error: &ErrorItem) -> (String, String, Vec<String>) {
        let (path, module) = self.texts();
        let used = match &module {
            Some(m) => format!("`{}` is used outside its module `{}`", path, m),
            None => format!("`{}` is used outside its module", path),
        };
        // A relative path that the copy writes as written: it names something of the item's module.
        let relative = (error.assumptions.iter()).any(|a| matches!(a, Assumption::Resolves(_)));
        let label = if relative {
            format!("relative path, not in scope where `{}!` is called", path)
        } else {
            let module = module.map_or("its module".to_string(), |m| format!("`{}`", m));
            format!("cannot be carried, so `{}!` works only in {}", path, module)
        };
        let mut notes = vec![used];
        notes.extend(error.notes.iter().map(|(_, note)| note.clone()));
        notes.extend(error.help.iter().map(|(_, help)| help.clone()));
        (error.message.clone(), label, notes)
    }

    /// The check for one error: a `const _` item that compiles where the item's own names resolve
    /// (its module, function bodies and `use super::*` submodules) and fails elsewhere, with an
    /// error that underlines all of the error's syntax in the definition. The texts need Rust 1.78
    /// (`#[diagnostic::on_unimplemented]`); 1.85 keeps the error short
    /// (`#[diagnostic::do_not_recommend]`). Those attributes do not resolve in a
    /// `#[no_implicit_prelude]` module, where the check does not compile.
    ///
    /// The check is a `const _` item, so it cannot stand in an `impl` or `trait` block: emit it
    /// beside the impl. `krate` is the path of the `announce` crate where the tokens are emitted
    /// (`::announce` or `$crate`), the one the definition used; part of the check is in a module
    /// of its own, where a path that resolves only in the caller's module does not.
    fn check(&self, krate: &Path, error: &ErrorItem) -> TokenStream {
        let (message, label, notes) = self.texts_of(error);
        let name = self.path.segments.last().map(|s| s.ident.unraw());
        let name = name.map_or_else(|| "Item".to_string(), |n| n.to_string());
        let tr = Ident::new(&format!("InModuleOf_{}", name), Span::call_site());
        let span = self
            .path
            .segments
            .last()
            .map_or_else(Span::call_site, |s| s.ident.span());
        let id = Literal::u64_suffixed(self.id);
        // The texts are format strings of `on_unimplemented`: a brace is doubled.
        let lit =
            |s: &str| LitStr::new(&s.replace('{', "{{").replace('}', "}}"), Span::call_site());
        let (message, label) = (lit(&message), lit(&label));
        let notes: Vec<LitStr> = notes.iter().map(|n| lit(n)).collect();
        let texts = cfg!(announce_diagnostic).then(|| {
            quote! {
                #[diagnostic::on_unimplemented(
                    message = #message,
                    label = #label,
                    #(note = #notes),*
                )]
            }
        });
        let not_recommended =
            cfg!(announce_do_not_recommend).then(|| quote! { #[diagnostic::do_not_recommend] });
        // Every token has the caller's span, so rustc's note about the bound points at the call,
        // except the call itself: its first tokens are located at the start of the syntax and its
        // last at the end, so the error underlines all of it. `located_at` keeps the caller's
        // hygiene, so names still resolve there.
        let respan = crate::tokens::respan;
        let (first, last) = syntax_extent(&error.syntax)
            .or_else(|| syntax_extent(&self.path.to_token_stream()))
            .map_or((span, span), |(a, b)| {
                (span.located_at(a.span()), span.located_at(b.span()))
            });
        let paren = |inner: TokenStream, span: Span| {
            let mut group = Group::new(Delimiter::Parenthesis, inner);
            group.set_span(span);
            group
        };
        let konst = respan(quote! { const _: () = }, span);
        let head = respan(
            quote! {
                #[allow(unused_imports)]
                use #krate::__private::ContextFallback as _;
                use #krate::__private::Probe as __AnnounceProbe;
                // A module of its own: the attributes are resolved without the names of the
                // caller's module, where `diagnostic` may be an item of the user's. `pub(super)`
                // and not `pub`, which `unreachable_pub` would report.
                mod announce_check {
                    #texts
                    #[allow(non_camel_case_types)]
                    pub(super) trait #tr {}
                    #not_recommended
                    impl #tr for #krate::__private::ThisCallInTheModule {}
                    // Associated: the callee's path can then span the syntax (a free fn adds a
                    // second span, "required by a bound introduced by this call").
                    #[allow(dead_code)]
                    pub(super) struct Check;
                    impl Check {
                        pub(super) fn used_outside_its_module<T: #tr>(_: T) {}
                    }
                }
                #[allow(dead_code)]
                fn __check()
            },
            span,
        );
        let check = respan(quote! { announce_check::Check:: }, first);
        let method = respan(quote! { used_outside_its_module }, last);
        let probe = respan(quote! { __AnnounceProbe::<#id>.__announce_ctx }, first);
        let unit = paren(TokenStream::new(), last);
        let args = paren(quote! { #probe #unit }, last);
        let semi = respan(quote! { ; }, span);
        quote! { #konst { #head { #check #method #args #semi } } #semi }
    }
}

/// The first and last token of the syntax of an error, where it starts and ends: all of it. `None`
/// without tokens.
fn syntax_extent(ts: &TokenStream) -> Option<(TokenTree, TokenTree)> {
    let mut all = ts.clone().into_iter();
    let first = all.next()?;
    let last = all.last().unwrap_or_else(|| first.clone());
    Some((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use type_leak::{Leaker, Projection, Reason, Rules};

    fn tokens(s: &str) -> TokenStream {
        s.parse().unwrap()
    }

    fn squash(ts: impl ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    fn has(out: &str, needles: &[&str]) {
        for n in needles {
            assert!(out.contains(n), "`{}` in {}", n, out);
        }
    }

    /// The `type_leak(..)` META of `item` as announce writes it, with the repeater
    /// `crate::__repeater` and the id 7 (the rules of announce: `crate` paths, primitives and absolute paths are fine).
    fn meta_of(item: &syn::Item) -> TokenStream {
        let mut leaker =
            Leaker::with_rule(Rules::new().crate_paths().primitive().external_crates());
        let context = match item {
            syn::Item::Struct(i) => leaker.intern_struct(i),
            syn::Item::Trait(i) => leaker.intern_trait(i),
            syn::Item::Enum(i) => leaker.intern_enum(i),
            _ => panic!("struct, enum or trait"),
        };
        let projection = Projection::new(syn::parse_quote!(crate::__repeater), 7);
        TypeLeak::new(projection, context, leaker.into_referrer()).meta()
    }

    /// The call `a::NAME! => [META] { ITEM }` for an item written with `ts`.
    fn entry_of(call: &str, ts: TokenStream) -> TokenStream {
        let item: syn::Item = syn::parse2(ts.clone()).unwrap();
        let meta = meta_of(&item);
        let call = tokens(call);
        quote! { #call ! => [#meta] { #ts } }
    }

    fn same_context_out(input: TokenStream) -> TokenStream {
        let mut all = tokens("::announce,");
        all.extend(input);
        same_context(all)
    }

    #[test]
    fn the_extent_of_the_syntax_is_all_of_it() {
        for (syntax, first, last) in [
            ("Base", "Base", "Base"),
            ("&'static Local", "&", "Local"),
            ("dyn Base", "dyn", "Base"),
            ("[Local; 2]", "[Local ; 2]", "[Local ; 2]"),
            ("inner :: Base", "inner", "Base"),
            (":: std :: vec :: Vec < [u8 ; N] >", ":", ">"),
            ("Wrap < '_ >", "Wrap", ">"),
            ("two !", "two", "!"),
            ("'_", "'", "_"),
            ("()", "()", "()"),
        ] {
            let (start, end) = syntax_extent(&tokens(syntax)).unwrap();
            assert_eq!(
                (start.to_string(), end.to_string()),
                (first.to_string(), last.to_string()),
                "{}",
                syntax
            );
        }
        assert!(syntax_extent(&TokenStream::new()).is_none());
    }

    #[test]
    fn the_errors_that_get_a_check_are_the_distinct_ones() {
        // `Base` twice is one error; `Wrap<'_>` is another, and `Wrap<'_>` twice is one.
        let item: syn::Item = syn::parse_quote! {
            struct S<T: Base, U: Base>(Wrap<'_>, Wrap<'_>, T, U);
        };
        let table: TypeLeak = syn::parse2(meta_of(&item)).unwrap();
        let all = table.referrer.errors();
        assert_eq!(all.len(), 4, "{:?}", all);
        let messages: Vec<&str> = distinct(all).iter().map(|e| e.message.as_str()).collect();
        assert_eq!(
            messages,
            ["use absolute path: 'Base'", "use absolute path: 'Wrap<'_>'"]
        );
        // The same headline with another reason is another error.
        let mut other = all[0].clone();
        other.reason = Reason::Unreadable;
        assert_eq!(distinct(&[all[0].clone(), other]).len(), 2);
    }

    #[test]
    fn the_texts_are_type_leaks_with_the_way_in() {
        let item: syn::Item = syn::parse_quote! { struct S<T: Base>(T); };
        let table: TypeLeak = syn::parse2(meta_of(&item)).unwrap();
        let error = &table.referrer.errors()[0];
        let call = |path: &str| Call {
            path: syn::parse_str(path).unwrap(),
            id: 7,
        };
        let (message, label, notes) = call("deflib::lm::S").texts_of(error);
        assert_eq!(message, "use absolute path: 'Base'");
        assert_eq!(
            label,
            "relative path, not in scope where `deflib::lm::S!` is called"
        );
        assert_eq!(
            notes[0],
            "`deflib::lm::S` is used outside its module `deflib::lm`"
        );
        // Type-leak's own notes and help follow, the help last.
        let help = error.help_text().unwrap();
        assert_eq!(notes.last().map(String::as_str), Some(help));
        assert_eq!(notes.len(), 1 + error.notes.len() + 1);
        // A call without a module, and a leading `::`. (A leading `$crate` is left out; the UI
        // tests have it, as a proc macro of the tests cannot make an identifier of `$crate`.)
        assert_eq!(
            call("S").texts_of(error).2[0],
            "`S` is used outside its module"
        );
        assert_eq!(
            call("::a::S").texts(),
            ("::a::S".to_string(), Some("::a".to_string()))
        );
        // An error that is not about a path that must resolve (it assumes none) gets the other
        // label.
        let mut elsewhere = error.clone();
        elsewhere.reason = Reason::Unreadable;
        elsewhere.assumptions.clear();
        assert_eq!(
            call("a::S").texts_of(&elsewhere).1,
            "cannot be carried, so `a::S!` works only in `a`"
        );
        assert_eq!(
            call("S").texts_of(&elsewhere).1,
            "cannot be carried, so `S!` works only in its module"
        );
    }

    #[test]
    fn a_check_is_a_block_with_the_texts_and_the_probe() {
        let item: syn::Item = syn::parse_quote! { struct S<T: Base>(T); };
        let table: TypeLeak = syn::parse2(meta_of(&item)).unwrap();
        let mut error = table.referrer.errors()[0].clone();
        error.message = "use absolute path: '{ N }'".to_string();
        let call = Call {
            path: syn::parse_quote!(deflib::lm::S),
            id: 7,
        };
        let out = squash(call.check(&syn::parse_quote!(::announce), &error));
        assert!(
            out.starts_with("const_:()={") && out.ends_with("};"),
            "{}",
            out
        );
        has(
            &out,
            &[
                "use::announce::__private::ContextFallbackas_;use::announce::__private::Probeas__AnnounceProbe;",
                "traitInModuleOf_S{}",
                "implInModuleOf_Sfor::announce::__private::ThisCallInTheModule{}",
                "structCheck;implCheck{pub(super)fnused_outside_its_module<T:InModuleOf_S>(_:T){}}",
                "fn__check(){announce_check::Check::used_outside_its_module(__AnnounceProbe::<7u64>.__announce_ctx());}};",
            ],
        );
        // The trait and its attributes are in a module of their own, out of the caller's names;
        // the probe is called in the caller's scope.
        let (outside, inside) = out.split_once("modannounce_check{").unwrap();
        let (inside, call) = inside.split_once("}#[allow(dead_code)]fn__check").unwrap();
        assert!(
            !outside.contains("diagnostic") && !call.contains("diagnostic"),
            "{}",
            out
        );
        has(
            inside,
            &["pub(super)traitInModuleOf_S{}", "pub(super)structCheck;"],
        );
        assert!(call.contains("__announce_ctx"), "{}", out);
        let texts = out.contains("#[diagnostic::on_unimplemented(");
        assert_eq!(texts, cfg!(announce_diagnostic), "{}", out);
        if texts {
            // Braces of the message are doubled: they are format strings.
            has(
                &out,
                &[
                    "message=\"useabsolutepath:'{{N}}'\",",
                    "label=\"relativepath,notinscopewhere`deflib::lm::S!`iscalled\",",
                    "note=\"`deflib::lm::S`isusedoutsideitsmodule`deflib::lm`\",",
                    "note=\"write`Base`withanabsolutepath(e.g.`::my_crate::Base`)\"",
                ],
            );
        }
        let not_recommended = out.contains("#[diagnostic::do_not_recommend]");
        assert_eq!(not_recommended, cfg!(announce_do_not_recommend), "{}", out);
    }

    /// What `same_context` makes of `input`: the tokens before the call of the next element, and
    /// the input that the next element gets.
    fn split(out: TokenStream) -> (TokenStream, Input) {
        let mut tokens: Vec<TokenTree> = out.into_iter().collect();
        let call = match tokens.pop() {
            Some(TokenTree::Group(call)) if call.delimiter() == Delimiter::Brace => call,
            other => panic!("the call of the next element, not {:?}", other),
        };
        let (bang, name) = (tokens.pop().unwrap(), tokens.pop().unwrap());
        assert_eq!(
            squash(vec![name, bang].into_iter().collect::<TokenStream>()),
            "cb!"
        );
        (
            tokens.into_iter().collect(),
            syn::parse2(call.stream()).unwrap(),
        )
    }

    /// The `type_leak(..)` META of an entry, read.
    fn table(entry: &Entry) -> TypeLeak {
        entry.type_leak().unwrap().unwrap()
    }

    #[test]
    fn same_context_checks_each_entry_with_errors_and_forwards_the_rest() {
        let failing = entry_of(
            "a::Leaky",
            quote! { pub struct Leaky<T: Base>(pub T, pub u8); },
        );
        let trait_ = entry_of(
            "a::Other",
            quote! { pub trait Other: Base { fn f(&self); } },
        );
        let clean = entry_of("a::Clean", quote! { pub struct Clean(pub u8); });
        let out = same_context_out(quote! { [sc!, cb!] #trait_ #clean #failing REST });
        let (checks, next) = split(out);
        // A check for each entry with errors, in the order of the definitions (the entries come
        // newest first), none for the clean one.
        let checks = squash(checks);
        assert_eq!(checks.matches("const_:()={").count(), 2, "{}", checks);
        assert!(
            checks.find("InModuleOf_Leaky").unwrap() < checks.find("InModuleOf_Other").unwrap()
        );
        assert!(!checks.contains("Clean"), "{}", checks);
        // The next element gets the list without the head, the entries in their order and REST.
        assert_eq!(squash(next.list.to_token_stream()), "[cb!]");
        assert_eq!(next.entries.len(), 3);
        assert_eq!(squash(&next.rest), "REST");
        // The errors of the failing entries are accepted, and `item_resolved` is fine with them.
        for entry in [&next.entries[0], &next.entries[2]] {
            assert!(table(entry).referrer.errors().is_empty());
            let item = entry.item_resolved().unwrap();
            assert_eq!(squash(&item), squash(&entry.item));
        }
        // The clean one is the same tokens.
        assert_eq!(squash(&next.entries[1]), squash(&clean));
    }

    #[test]
    fn the_accepted_table_is_the_table_with_its_errors_assumed() {
        let item: syn::Item = syn::parse_quote! {
            struct S<T: Base>(T, Local, Other<Self>);
        };
        let meta = meta_of(&item);
        let entry = quote! { a::S! => [#meta, my::info(1), type_leak_note] { #item } };
        let out = same_context_out(quote! { [sc!, cb!] #entry });
        let (_, next) = split(out);
        let (before, after): (TypeLeak, TypeLeak) =
            (syn::parse2(meta).unwrap(), table(&next.entries[0]));
        assert_eq!(before.referrer.errors().len(), 1);
        assert!(after.referrer.errors().is_empty());
        // The same table, apart from the error and the entries that need no `Self`: type-leak's
        // `assume` with a rule that vouches for all drops the error, and the entry `Local` goes.
        // The copy is in the module of the item, and writes both as written. `Other<Self>` stays.
        let accepted = before
            .referrer
            .clone()
            .assume(|_: &Assumption, _: Place| true);
        assert_eq!(squash(&after.referrer), squash(&accepted));
        assert_ne!(squash(&after.referrer), squash(&before.referrer));
        assert_eq!(before.referrer.iter().count(), 2);
        assert_eq!(after.referrer.iter().count(), 1);
        assert_eq!(after.context, before.context);
        assert_eq!(after.projection.id, 7);
        assert_eq!(squash(&after.projection.path), "crate::__repeater");
        // The other elements of META, and the item, are untouched.
        let metas: Vec<String> = next.entries[0].meta.iter().skip(1).map(squash).collect();
        assert_eq!(metas, ["my::info(1)", "type_leak_note"]);
        assert_eq!(squash(&next.entries[0].item), squash(&item));
        // The item is as written where the error was and where the entry went, and written through
        // the repeater where an entry is left.
        let resolved = squash(next.entries[0].item_resolved().unwrap());
        assert!(
            resolved.starts_with("structS<T:Base>(T,Local,crate::__repeater_proj!("),
            "{}",
            resolved
        );
    }

    #[test]
    fn only_the_referrer_of_the_table_is_rewritten() {
        let item: syn::Item = syn::parse_quote! { pub struct S<T: Base>(pub T); };
        let meta = meta_of(&item).to_string();
        // Keys that a later version adds stay where they are, also one that looks like `referrer`.
        let meta = meta.replace(
            "id = 7u64 ,",
            "id = 7u64 , future = [1, 2], flag, other = referrer, later = { referrer = [x] },",
        );
        let entry = format!("a::S! => [{}] {{ pub struct S<T: Base>(pub T); }}", meta);
        let out = same_context_out(tokens(&format!("[sc!, cb!] {}", entry)));
        let (_, next) = split(out);
        let args = squash(next.entries[0].meta[0].args.clone().unwrap());
        has(
            &args,
            &[
                "repeater=crate::__repeater,id=7u64,future=[1,2],flag,other=referrer,later={referrer=[x]},context=",
                "referrer=[\"type-leak-format-",
            ],
        );
        assert!(!args.contains('@'), "{}", args);
        assert!(table(&next.entries[0]).referrer.errors().is_empty());
    }

    #[test]
    fn entries_without_errors_pass_through_unchanged() {
        let clean = entry_of("a::Clean", quote! { pub struct Clean(pub u8); });
        // A table without errors, no table, a table of a user (`my::type_leak(1)` is no table of
        // announce's) and an item that would not parse as a table.
        let plain = tokens("a::Plain! => [] { pub struct Plain; }");
        let user = tokens("a::User! => [my::type_leak(1), x::type_leak] { pub struct User; }");
        let input = quote! { [sc!, cb!] #clean #plain #user REST };
        let (checks, next) = split(same_context_out(input.clone()));
        assert!(checks.is_empty(), "{}", checks);
        let again: Input = syn::parse2(quote! { [cb!] #clean #plain #user REST }).unwrap();
        let (a, b): (Vec<_>, Vec<_>) = (
            next.entries.iter().map(squash).collect(),
            again.entries.iter().map(squash).collect(),
        );
        assert_eq!(a, b);
        assert_eq!(squash(&next.rest), "REST");
        // A second `same_context!` after the first has nothing to check: the errors are accepted.
        let failing = entry_of("a::Leaky", quote! { pub struct Leaky<T: Base>(pub T); });
        let (checks, next) = split(same_context_out(quote! { [sc!, cb!] #failing }));
        assert!(!checks.is_empty());
        let accepted = &next.entries[0];
        let second = quote! { [sc!, cb!] #accepted };
        let (checks, again) = split(same_context_out(second));
        assert!(checks.is_empty(), "{}", checks);
        assert_eq!(squash(&again.entries[0]), squash(accepted));
    }

    #[test]
    fn same_context_at_the_end_of_the_chain_and_in_expression_position() {
        let failing = entry_of("a::Leaky", quote! { pub struct Leaky<T: Base>(pub T); });
        // Only the checks at the end of the chain.
        let out = same_context_out(quote! { [sc!] #failing });
        let text = squash(&out);
        assert!(
            text.starts_with("const_:()={") && text.ends_with("};"),
            "{}",
            text
        );
        assert!(!text.contains("cb!"), "{}", text);
        // In expression position the checks are statements of a block.
        let out = same_context_out(quote! { (expr) [sc!, cb!] #failing });
        let text = squash(&out);
        assert!(
            text.starts_with("{const_:()={") && text.contains("cb!{"),
            "{}",
            text
        );
        assert!(text.ends_with('}'), "{}", text);
        // Nothing to check there: the block holds the call.
        let clean = entry_of("a::Clean", quote! { pub struct Clean(pub u8); });
        let out = same_context_out(quote! { (expr) [sc!, cb!] #clean });
        assert!(squash(&out).starts_with("{cb!{"), "{}", squash(&out));
    }

    #[test]
    fn errors_are_compile_errors() {
        let error = |input: &str| try_same_context(tokens(input)).unwrap_err().to_string();
        assert!(same_context(tokens("::announce [sc!]"))
            .to_string()
            .contains("compile_error"));
        assert!(error("::announce [sc!]").contains("expected `,`"));
        // A call that parses is `Ok`.
        let call = "::announce, [sc!, cb!] a::S! => [] { struct S; }";
        assert!(try_same_context(tokens(call)).is_ok());
        // A table that cannot be read is an error, not a pass.
        let broken = "a::B! => [type_leak(id = 1u64)] { struct B; }";
        let err = error(&format!("::announce, [sc!, cb!] {}", broken));
        assert!(err.contains("older `announce`"), "{}", err);
    }
}
