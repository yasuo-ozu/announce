//! The check of `Entry::same_context_check`: for an error of type-leak in the table of a
//! definition with a `repeater`, an item that compiles only where the call is in the module of
//! the definition.
//!
//! A definition with a `repeater` and errors in the `referrer` of its `type_leak(..)` META has
//! parts that a callback may copy as written (a relative trait path in a bound, a relative value
//! path, ..). They resolve in the item's module only. The definer put a marker next to the item
//! (`generate::here_marker`) that answers with the type of its module, `__AnnounceModule<HASH>`
//! (the hash of `module_path!()` there), through the probe of the repeater. The check asks the
//! probe where the call is, and wants the answer to implement a trait that only the type of the
//! module where the check itself expands implements:
//!
//! - in the module of the item, in its function bodies and blocks, the answer is that type;
//! - in a submodule, also one with `use super::*` (the marker is in scope there), the marker
//!   answers the parent's type: the check fails;
//! - elsewhere the marker is not in scope: only the fallback of the check answers, and the check
//!   fails.
//!
//! Everything the check names is in the repeater module of the table, so it needs no path to
//! `announce` at the call.

use crate::format::{Entry, TypeLeak};
use proc_macro2::{Delimiter, Group, Ident, Literal, Span, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::{LitStr, Path};
use template_quote::{quote, ToTokens};
use type_leak::{Assumption, ErrorItem};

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

/// The call of the trampoline whose entry is checked, and the table of the entry.
pub(crate) struct Call {
    /// The path the caller wrote, without the `!`: its last segment carries the call's span.
    path: Path,
    /// The `id` of the `type_leak(..)`: the `ID` of the probe of the marker next to the item.
    id: u64,
    /// The repeater module of the table (`$crate::__repeater`): where the check finds the probe,
    /// the module type, the hash and `module_path!`.
    repeater: Path,
}

impl Call {
    pub(crate) fn new(entry: &Entry, table: &TypeLeak) -> Self {
        Call {
            path: entry.key.path(),
            id: table.projection.id,
            repeater: table.projection.path.clone(),
        }
    }

    /// One check for each distinct error of `errors` (the same message and reason is one error).
    pub(crate) fn checks(&self, errors: &[ErrorItem]) -> TokenStream {
        let mut out = TokenStream::new();
        for error in distinct(errors) {
            out.extend(self.check(error));
        }
        out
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
        // A relative path that the copy writes as written: it names something of the item's
        // module. A submodule may have the name in scope too, for another item.
        let relative = (error.assumptions.iter()).any(|a| matches!(a, Assumption::Resolves(_)));
        let label = if relative {
            format!("relative path: resolves only in the module of `{}`", path)
        } else {
            let module = module.map_or("its module".to_string(), |m| format!("`{}`", m));
            format!("cannot be carried, so `{}!` works only in {}", path, module)
        };
        let mut notes = vec![used];
        notes.extend(error.notes.iter().map(|(_, note)| note.clone()));
        notes.extend(error.help.iter().map(|(_, help)| help.clone()));
        (error.message.clone(), label, notes)
    }

    /// The check for one error: a `const _` item that compiles in the module of the item
    /// (function bodies and blocks there too) and fails elsewhere, with an error that underlines
    /// all of the error's syntax in the definition. The texts need Rust 1.78
    /// (`#[diagnostic::on_unimplemented]`); 1.85 keeps the error short
    /// (`#[diagnostic::do_not_recommend]`). Those attributes do not resolve in a
    /// `#[no_implicit_prelude]` module, where the check does not compile.
    ///
    /// The check is a `const _` item, so it cannot stand in an `impl` or `trait` block: emit it
    /// beside the impl.
    ///
    /// The marker answers with the type of the module it is in (`__AnnounceModule<HASH>`), and the
    /// check has an impl of a trait for the type of the module where it expands (`module_path!()`
    /// is the caller's): the function that the answer is passed to wants the trait. The trait that
    /// the texts are on is implemented for what has that impl, so that the attributes are in a
    /// module of their own, where they resolve without the names of the caller's module
    /// (`diagnostic` may be an item of the user's). Only the one impl, which needs
    /// `module_path!()`, and the call, which needs the marker, are in the caller's.
    fn check(&self, error: &ErrorItem) -> TokenStream {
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
        let repeater = &self.repeater;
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
        // The repeater under a name of the block, so that no `$crate` is in the expression of the
        // call: `$crate` keeps its own span, which is at `repeater = ..` of the definition, and
        // rustc would point there too.
        let alias = Ident::new("announce_repeater", Span::call_site());
        let here = quote! {
            #alias::__AnnounceModule<{
                #alias::__announce_module_hash(#alias::__announce_module_path!())
            }>
        };
        let konst = respan(quote! { const _: () = }, span);
        let head = respan(
            quote! {
                mod announce_check {
                    // Implemented for the type of the module where this expands, and for that
                    // one only. Before `do_not_recommend` (Rust 1.85) a failure is reported for
                    // this trait, so it has the texts too.
                    #texts
                    pub(super) trait Here {}
                    #texts
                    #[allow(non_camel_case_types)]
                    pub(super) trait #tr {}
                    #not_recommended
                    impl<T: Here> #tr for T {}
                    // Associated: the callee's path can then span the syntax (a free fn adds a
                    // second span, "required by a bound introduced by this call").
                    #[allow(dead_code)]
                    pub(super) struct Check;
                    impl Check {
                        pub(super) fn used_outside_its_module<T: #tr>(_: T) {}
                    }
                    // What the call answers where the marker of the definition is not in scope.
                    #[allow(dead_code)]
                    pub(super) struct Elsewhere;
                    #[allow(dead_code)]
                    pub(super) trait Fallback {
                        fn __announce_ctx(self) -> Elsewhere;
                    }
                    impl<const R: u64> Fallback for &#repeater::__AnnounceProbe<R> {
                        fn __announce_ctx(self) -> Elsewhere {
                            Elsewhere
                        }
                    }
                }
                #[allow(unused_imports)]
                use announce_check::Fallback as _;
                use #repeater as #alias;
                // The module where this expands: the hash of its path is a constant argument.
                impl announce_check::Here for #here {}
                #[allow(dead_code)]
                fn __check()
            },
            span,
        );
        let check = respan(quote! { announce_check::Check:: }, first);
        let method = respan(quote! { used_outside_its_module }, last);
        let probe = respan(
            quote! { #alias::__AnnounceProbe::<#id>.__announce_ctx },
            first,
        );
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
    use crate::format::Input;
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

    /// The call `a::NAME! => [META] { ITEM }` for an item written with `ts`, as an entry.
    fn entry_of(call: &str, ts: TokenStream) -> Entry {
        let item: syn::Item = syn::parse2(ts.clone()).unwrap();
        let meta = meta_of(&item);
        let call = tokens(call);
        let input: Input = syn::parse2(quote! { [cb!] #call ! => [#meta] { #ts } }).unwrap();
        input.entries[0].clone()
    }

    /// The call of `path` with the table of `S<T: Base>`, to read the texts of its error.
    fn call(path: &str) -> Call {
        Call {
            path: syn::parse_str(path).unwrap(),
            id: 7,
            repeater: syn::parse_quote!(crate::__repeater),
        }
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
        let (message, label, notes) = call("deflib::lm::S").texts_of(error);
        assert_eq!(message, "use absolute path: 'Base'");
        // In a submodule the name may be in scope for another item: it resolves only in the module.
        assert_eq!(
            label,
            "relative path: resolves only in the module of `deflib::lm::S`"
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
        let out = squash(call("deflib::lm::S").check(&error));
        assert!(
            out.starts_with("const_:()={") && out.ends_with("};"),
            "{}",
            out
        );
        let module =
            "announce_repeater::__AnnounceModule<{announce_repeater::__announce_module_hash(\
                      announce_repeater::__announce_module_path!())}>";
        has(
            &out,
            &[
                "pub(super)traitHere{}",
                "traitInModuleOf_S{}",
                "impl<T:Here>InModuleOf_SforT{}",
                "structCheck;implCheck{pub(super)fnused_outside_its_module<T:InModuleOf_S>(_:T){}}",
                // The fallback, for where the marker of the definition is not in scope.
                "pub(super)structElsewhere;",
                "traitFallback{fn__announce_ctx(self)->Elsewhere;}\
                 impl<constR:u64>Fallbackfor&crate::__repeater::__AnnounceProbe<R>{\
                 fn__announce_ctx(self)->Elsewhere{Elsewhere}}}",
                "#[allow(unused_imports)]useannounce_check::Fallbackas_;",
                // The repeater under a name of the block, for the expressions.
                "usecrate::__repeaterasannounce_repeater;",
                // The module where this expands, outside the module of the check, where
                // `module_path!()` is the caller's, and the call of the marker.
                &format!("implannounce_check::Herefor{}{{}}", module),
                "fn__check(){announce_check::Check::used_outside_its_module(\
                 announce_repeater::__AnnounceProbe::<7u64>.__announce_ctx());}};",
            ],
        );
        // Nothing names `announce`: only the repeater, so any crate can emit it.
        assert!(
            !out.contains("announce::") && !out.contains("__private"),
            "{}",
            out
        );
        // The traits and the attributes are in a module of their own, out of the caller's names;
        // the impl, which needs `module_path!()`, and the call, which needs the marker, are in the
        // caller's scope.
        let (outside, inside) = out.split_once("modannounce_check{").unwrap();
        let (inside, caller) = inside.split_once("}#[allow(unused_imports)]").unwrap();
        assert!(
            !outside.contains("diagnostic") && !caller.contains("diagnostic"),
            "{}",
            out
        );
        has(
            inside,
            &[
                "pub(super)traitHere{}",
                "pub(super)traitInModuleOf_S{}",
                "pub(super)structCheck;",
            ],
        );
        assert!(!inside.contains("module_path"), "{}", out);
        assert!(
            caller.contains("module_path!()") && caller.contains("__announce_ctx"),
            "{}",
            out
        );
        let texts = out.contains("#[diagnostic::on_unimplemented(");
        assert_eq!(texts, cfg!(announce_diagnostic), "{}", out);
        if texts {
            // Braces of the message are doubled: they are format strings.
            has(
                &out,
                &[
                    "message=\"useabsolutepath:'{{N}}'\",",
                    "label=\"relativepath:resolvesonlyinthemoduleof`deflib::lm::S`\",",
                    "note=\"`deflib::lm::S`isusedoutsideitsmodule`deflib::lm`\",",
                    "note=\"write`Base`withanabsolutepath(e.g.`::my_crate::Base`)\"",
                ],
            );
        }
        let not_recommended = out.contains("#[diagnostic::do_not_recommend]");
        assert_eq!(not_recommended, cfg!(announce_do_not_recommend), "{}", out);
    }

    #[test]
    fn the_repeater_is_the_one_of_the_table() {
        // Everything the check names is in the module of the table, wherever that is.
        let entry = entry_of("a::S", quote! { pub struct S<T: Base>(pub T); });
        let table = entry.type_leak().unwrap().unwrap();
        let projection = Projection::new(syn::parse_quote!(crate::deep::__other), 7);
        let table = TypeLeak::new(projection, table.context, table.referrer);
        let errors = table.referrer.errors().to_vec();
        let out = squash(Call::new(&entry, &table).checks(&errors));
        has(
            &out,
            &[
                "usecrate::deep::__otherasannounce_repeater;",
                "&crate::deep::__other::__AnnounceProbe<R>",
            ],
        );
        assert!(!out.contains("__repeater"), "{}", out);
    }

    #[test]
    fn same_context_check_is_one_check_for_each_distinct_error() {
        let entry = entry_of(
            "a::Leaky",
            quote! { pub struct Leaky<T: Base, U: Base>(pub T, pub U, pub Wrap<'_>); },
        );
        let table = entry.type_leak().unwrap().unwrap();
        let errors = table.referrer.errors();
        assert_eq!(errors.len(), 3, "{:?}", errors);
        let out = squash(entry.same_context_check(errors).unwrap());
        // `Base` twice and `Wrap<'_>`: two checks, each a `const _` item of its own.
        assert_eq!(out.matches("const_:()={").count(), 2, "{}", out);
        has(
            &out,
            &[
                "InModuleOf_Leaky",
                "__announce_ctx()",
                "announce_repeater::__AnnounceProbe::<7u64>",
            ],
        );
        // Part of the errors: only those.
        let one = squash(entry.same_context_check(&errors[..1]).unwrap());
        assert_eq!(one.matches("const_:()={").count(), 1, "{}", one);
        // A `&ReferrerError` is the slice, as a callback passes it.
        let mut item: syn::Item = entry.item().unwrap();
        let err = table.resolve(&mut item).unwrap_err();
        let out = entry.same_context_check(&err).unwrap();
        assert_eq!(squash(out).matches("const_:()={").count(), 2);
    }

    #[test]
    fn same_context_check_of_no_errors_is_nothing() {
        // Also for an entry with no table at all: there is nothing to check.
        let plain: Input = syn::parse_quote! { [cb!] a::Plain! => [] { pub struct Plain; } };
        assert!(plain.entries[0].same_context_check(&[]).unwrap().is_empty());
        let clean = entry_of("a::Clean", quote! { pub struct Clean(pub u8); });
        assert!(clean.same_context_check(&[]).unwrap().is_empty());
    }

    #[test]
    fn same_context_check_needs_the_table_of_the_entry() {
        let item: syn::Item = syn::parse_quote! { struct S<T: Base>(T); };
        let table: TypeLeak = syn::parse2(meta_of(&item)).unwrap();
        let errors = table.referrer.errors().to_vec();
        // The entry has no `type_leak(..)` META: its definition has no `repeater`.
        let plain: Input = syn::parse_quote! { [cb!] a::S! => [] { struct S<T: Base>(T); } };
        let err = plain.entries[0].same_context_check(&errors).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("`a::S!`") && text.contains("no `repeater`"),
            "{}",
            text
        );
        // A table that cannot be read is an error, not a pass.
        let broken: Input =
            syn::parse_quote! { [cb!] a::B! => [type_leak(id = 1u64)] { struct B; } };
        let err = broken.entries[0].same_context_check(&errors).unwrap_err();
        assert!(err.to_string().contains("older `announce`"), "{}", err);
    }
}
