//! What the capture derive emits for an item, [`emit`]: the trampoline, the `Announce`
//! impl, the checks and the rest.

use super::arms::trampoline_with;
use super::{compiled, ident_vis, plain, Pass, Prepared, CFG, CUT_CFG, DOC};
use crate::format::OwnedAttrs;
use crate::options::Options;
use crate::timing::Timer;
use crate::tokens::{contains_ident, hex};
use proc_macro2::{Ident, Literal, Span, TokenStream};
use syn::visit::Visit;
use syn::{Item, Path, Result};
use template_quote::{quote, ToTokens};

/// A mention of an identifier, in the tokens that `syn` leaves unparsed (a macro
/// invocation, the arguments of an attribute) and in the tree.
struct Mentions {
    word: &'static str,
    found: bool,
}

impl<'ast> Visit<'ast> for Mentions {
    fn visit_ident(&mut self, i: &'ast Ident) {
        self.found |= i == self.word;
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.found |= contains_ident(m.tokens.clone(), self.word);
        syn::visit::visit_macro(self, m);
    }

    fn visit_attribute(&mut self, a: &'ast syn::Attribute) {
        // A `#[cfg]` is not part of the item that is announced (it is marked).
        if a.path().is_ident(CUT_CFG) {
            return;
        }
        if let syn::Meta::List(l) = &a.meta {
            self.found |= contains_ident(l.tokens.clone(), self.word);
        }
        syn::visit::visit_attribute(self, a);
    }

    fn visit_type_impl_trait(&mut self, i: &'ast syn::TypeImplTrait) {
        self.found |= self.word == "impl";
        syn::visit::visit_type_impl_trait(self, i);
    }
}

fn mentions<'a, T>(
    word: &'static str,
    visit: impl FnOnce(&mut Mentions, &'a T),
    node: &'a T,
) -> bool {
    let mut m = Mentions { word, found: false };
    visit(&mut m, node);
    m.found
}

/// Conservative test for "`dyn Trait` is certainly a valid type", so that the
/// marker impl can never break the definer's build.
fn trait_is_simple_dyn(t: &syn::ItemTrait) -> bool {
    // Any generic parameter, lifetimes included (`impl Announce for dyn L` does
    // not compile for `trait L<'a>`).
    if !t.generics.params.is_empty() || t.generics.where_clause.is_some() || t.auto_token.is_some()
    {
        return false;
    }
    let supers_ok = t.supertraits.iter().all(|b| match b {
        syn::TypeParamBound::Lifetime(_) => true,
        // Only the std auto traits by full path: a user trait that is merely
        // *named* `Send` may have associated types.
        syn::TypeParamBound::Trait(tb) => {
            let p = tb.path.to_token_stream().to_string().replace(' ', "");
            tb.lifetimes.is_none()
                && matches!(
                    p.trim_start_matches("::"),
                    "core::marker::Send"
                        | "core::marker::Sync"
                        | "std::marker::Send"
                        | "std::marker::Sync"
                )
        }
        _ => false,
    });
    if !supers_ok {
        return false;
    }
    t.items.iter().all(|ti| match ti {
        syn::TraitItem::Fn(f) => {
            let sig = &f.sig;
            let receiver_ok = matches!(
                sig.inputs.first(),
                Some(syn::FnArg::Receiver(r)) if r.reference.is_some() && r.colon_token.is_none()
            );
            receiver_ok
                && sig.asyncness.is_none()
                && sig
                    .generics
                    .params
                    .iter()
                    .all(|p| matches!(p, syn::GenericParam::Lifetime(_)))
                && sig.generics.where_clause.is_none()
                && sig
                    .inputs
                    .iter()
                    .skip(1)
                    .all(|a| !mentions("Self", |m, a| m.visit_fn_arg(a), a))
                && !mentions("Self", |m, o| m.visit_return_type(o), &sig.output)
                && !mentions("impl", |m, s| m.visit_signature(s), sig)
        }
        _ => false,
    })
}

/// The `Announce` impl, if `generate` writes one. Its generics are those of the
/// item, without the attributes of the parameters. It allows `deprecated` (it names the item,
/// which may be `#[deprecated]`) and, for a struct, enum or union, `single_use_lifetimes` (the
/// lifetimes are copied from the item).
fn marker_impl(item: &Item, opts: &Options) -> TokenStream {
    // `emit_item = false` means the item is emitted (and its `Announce` impl owned) by
    // someone else, so a second announcement cannot conflict with it. A mock is a
    // stand-in, not the real item.
    if opts.mock.is_some() || !opts.emit_item {
        return TokenStream::new();
    }
    match item {
        Item::Struct(syn::ItemStruct {
            ident, generics, ..
        })
        | Item::Enum(syn::ItemEnum {
            ident, generics, ..
        })
        | Item::Union(syn::ItemUnion {
            ident, generics, ..
        }) => {
            let announce = opts.announce();
            let mut generics = generics.clone();
            for p in generics.params.iter_mut() {
                match p {
                    syn::GenericParam::Type(t) => t.attrs.clear(),
                    syn::GenericParam::Lifetime(l) => l.attrs.clear(),
                    syn::GenericParam::Const(c) => c.attrs.clear(),
                }
            }
            let (ig, tg, wc) = generics.split_for_impl();
            // `deprecated`: the impl names the item, and is no use of it that the author wrote.
            // `single_use_lifetimes` (allow by default): the lifetimes of the item are
            // used once in the impl, as they are copied from it.
            quote! {
                #[allow(deprecated, single_use_lifetimes)]
                impl #ig #announce::Announce for #ident #tg #wc {}
            }
        }
        Item::Trait(t) if trait_is_simple_dyn(t) => {
            let announce = opts.announce();
            let ident = &t.ident;
            quote! {
                #[allow(deprecated)]
                impl #announce::Announce for dyn #ident {}
            }
        }
        _ => TokenStream::new(),
    }
}

/// The marker of the table `id`, next to the item: a private trait implemented for the probe
/// `REPEATER::__AnnounceProbe<id>`, which answers with the hash of this module's path
/// (`REPEATER::__AnnounceModule<HASH>`). `REPEATER` is the `repeater` of the item, which has the
/// probe, the hash and `module_path!` (`define_repeater!`), so the marker needs no other path.
///
/// The check of `Entry::same_context_check` calls the method on that probe. It finds this trait
/// where the trait is in scope, which is this module, its function bodies and the submodules that
/// `use super::*`; elsewhere only the fallback of the check is found. Where the trait is found,
/// the check compares the hash of the module where it expands with the answer: only the module
/// of the item compares equal, and a submodule (also one with the trait in scope) does not.
/// Emitted for an item whose table has errors of type-leak: parts that resolve in the item's
/// module only.
fn here_marker(repeater: &Path, random: u64) -> TokenStream {
    let name = Ident::new(
        &format!("__AnnounceHere_{}", hex(random)),
        Span::call_site(),
    );
    let id = Literal::u64_suffixed(random);
    quote! {
        #[doc(hidden)]
        #[allow(non_camel_case_types, dead_code)]
        trait #name {
            fn __announce_ctx(self) -> #repeater::__AnnounceModule<{
                #repeater::__announce_module_hash(#repeater::__announce_module_path!())
            }>;
        }
        impl #name for #repeater::__AnnounceProbe<#id> {
            fn __announce_ctx(self) -> #repeater::__AnnounceModule<{
                #repeater::__announce_module_hash(#repeater::__announce_module_path!())
            }> {
                #repeater::__AnnounceModule
            }
        }
    }
}

/// Whether `generate` emits the real item itself: when something is removed from
/// it, the capture derive emits it instead of `#[announce]`.
fn emits_real_item(opts: &Options, owned: &OwnedAttrs) -> bool {
    !owned.is_empty() && opts.emit_item && opts.mock.is_none()
}

/// The real item, if `generate` emits it ([`emits_real_item`]).
pub(crate) fn real_item(prep: &Prepared, opts: &Options, owned: &OwnedAttrs) -> TokenStream {
    if emits_real_item(opts, owned) {
        compiled(prep)
    } else {
        TokenStream::new()
    }
}

/// What `generate` of the tests does, for a [`Prepared`] item. The steps are timed by `t`
/// (the caller has ended the step of `prepare`).
pub(crate) fn emit(
    prep: &Prepared,
    opts: &Options,
    random: u64,
    owned: &OwnedAttrs,
    t: &mut Timer,
) -> Result<TokenStream> {
    let item = &prep.item;
    let (ident, vis) = ident_vis(item)?;
    // The options were checked when they were parsed. `Options` can be built by hand too
    // (`announce::machinery`), and the trampoline would list a check or `meta` entry named
    // `mock`, `type_leak` or `attrs` as an element of announce's.
    opts.check_reserved()?;

    // What the compiler sees: without the owned attributes, with the docs.
    let real_item = real_item(prep, opts, owned);
    // What callbacks and checks get: the same item, without its docs unless
    // `docs = true` (a smaller trampoline). Made only for the checks; the
    // trampoline makes its payload in its own pass.
    let checks_item = (!opts.checks.is_empty()).then(|| plain(prep));
    let format = crate::format::format_prefix();
    let checks = opts.checks.iter().map(|c| {
        let p = &c.path;
        let a = c.args.clone().unwrap_or_default();
        quote! { #p! { #format (#a), #checks_item } }
    });
    // A mock is not emitted, but it is type-checked where it is written. A block is no module,
    // so the names in it resolve as at the item (`super::`, `self::`, private items, the items
    // of a function body), and nothing can name the item from outside. `const _` is also where
    // an impl is no `non_local_definitions`. Nothing uses the copy (`dead_code`,
    // `unused_imports`, `unused_variables`), it is unreachable by design (`unreachable_pub`),
    // and the name is the item's (`non_camel_case_types`, as a mock of std names it).
    let mock_copy = opts.mock.as_ref().map(|_| {
        let compiled = compiled(prep);
        quote! {
            #[allow(
                dead_code,
                non_camel_case_types,
                unreachable_pub,
                unused_imports,
                unused_variables
            )]
            const _: () = {
                #compiled
            };
        }
    });
    t.step("views");
    let marker = marker_impl(item, opts);
    t.step("marker");

    // `repeater` is required when the item has types that do not resolve
    // outside this crate. Without a `repeater` nothing is carried: a relative type, and every
    // error of type-leak that a copy as written has, is an error here, all at once. With one, a type that has no impl is an
    // error here, and the errors of type-leak are in the table, for the consumer; a table that
    // has some also gets the marker that `Entry::same_context_check` looks for.
    //
    // Either way the definition gets the check that the primitive names that a callback copies
    // as written are the primitives here (`Leaker::assertions()`), for every item that
    // type-leak analyses.
    let outcome = crate::leak::table(item, opts, random)?;
    let assertions = outcome.assertions;
    let (leak_impls, leak_meta) = (outcome.impls, outcome.meta);
    let here = match &opts.repeater {
        Some(repeater) if outcome.has_errors => here_marker(repeater, random),
        _ => TokenStream::new(),
    };
    t.step("analysis");
    let payload = match &checks_item {
        // The item of the checks has lost what the payload loses already.
        Some(plain) => (
            plain,
            Pass {
                cut: 0,
                watch: false,
                escape: true,
                krate: true,
            },
        ),
        None => (
            &prep.printed,
            Pass {
                cut: CFG | DOC,
                watch: prep.found.any(),
                escape: true,
                krate: true,
            },
        ),
    };
    let tramp = trampoline_with(&ident, &vis, opts, owned, random, payload, leak_meta, t);

    Ok(quote! {
        #real_item
        #tramp
        #leak_impls
        #assertions
        #here
        #(#checks)*
        #mock_copy
        #marker
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate::prepare;
    use crate::generate::tests::{prepared, squash, strip_true_cfgs};
    use proc_macro2::TokenTree;

    /// Everything the `__Capture` derive emits for one cfg-evaluated item.
    ///
    /// `owned` are the attribute names that the checks own. The payload and the
    /// checks get the item with those attributes, since callbacks and checks read
    /// them. The copies that rustc compiles lose them: the real item (which this
    /// emits, instead of `#[announce]`, whenever there is anything to remove) and
    /// the copy of a `mock`.
    ///
    /// The payload and the checks also lose the string doc attributes, unless
    /// `opts.docs` is set; they get the same item. The copies that rustc compiles
    /// keep their docs, so rustdoc shows what the author wrote.
    fn generate(
        item: Item,
        opts: &Options,
        random: u64,
        owned: &OwnedAttrs,
    ) -> Result<TokenStream> {
        let prep = prepare(item, None, opts, owned);
        emit(&prep, opts, random, owned, &mut Timer::off())
    }

    /// What stands in for `generate` when it fails: the real item, if `generate`
    /// would have emitted it. Without it the error would be followed by errors about
    /// the missing item.
    fn real_item_on_error(item: Item, opts: &Options, owned: &OwnedAttrs) -> TokenStream {
        if !emits_real_item(opts, owned) {
            return TokenStream::new();
        }
        real_item(&prepare(item, None, opts, owned), opts, owned)
    }

    fn generate_for(opts: &str, owned: &[&str], item: TokenStream) -> String {
        let opts: Options = syn::parse2(opts.parse().unwrap()).unwrap();
        let item: Item = syn::parse2(item).unwrap();
        squash(generate(item, &opts, 3, &OwnedAttrs::from_strs(owned)).unwrap())
    }

    /// The check of one primitive name, as `Leaker::assertions()` writes it, as `squash` prints it.
    fn check_of(name: &str) -> String {
        format!(
            "fn__type_leak_assert_{0}_is_primitive(x:&{0})->&::core::primitive::{0}{{x}}",
            name
        )
    }

    /// The names that the output of `generate_for` checks, in the order of the output.
    fn checked_names(out: &str) -> Vec<&str> {
        let mut names = Vec::new();
        for part in out.split("fn__type_leak_assert_").skip(1) {
            names.push(part.split("_is_primitive").next().unwrap());
        }
        names
    }

    #[test]
    fn the_definition_checks_the_primitive_names_that_a_callback_copies_as_written() {
        let head = "#[allow(dead_code,non_snake_case)]const_:()={";
        let attr = "announce = ::l::announce";
        let repeater = "announce = ::l::announce, repeater = crate::__repeater";
        // No relative path, so no table: each name once.
        let out = generate_for(
            attr,
            &[],
            quote! { pub struct S { pub a: u32, pub b: u8, pub c: [u32; 2], pub d: ::std::vec::Vec<u8> } },
        );
        assert_eq!(checked_names(&out), ["u32", "u8"], "{}", out);
        let want = format!("{}{}{}}};", head, check_of("u32"), check_of("u8"));
        assert!(out.contains(&want), "{}\n{}", out, want);
        // The same item with a `repeater`, which has a table: the same names (the order may
        // differ).
        let out = generate_for(
            repeater,
            &[],
            quote! { pub struct S { pub a: u32, pub b: u8, pub c: [u32; 2], pub d: ::std::vec::Vec<u8> } },
        );
        let mut names = checked_names(&out);
        names.sort();
        assert_eq!(names, ["u32", "u8"], "{}", out);
        assert!(out.contains(&check_of("u8")) && out.contains(&check_of("u32")));
        // A table and a relative type: the impls, the META and the check.
        let out = generate_for(
            repeater,
            &[],
            quote! { pub struct S { pub a: u8, pub b: Local } },
        );
        assert_eq!(checked_names(&out), ["u8"], "{}", out);
        assert!(
            out.contains("impl") && out.contains("type_leak(repeater"),
            "{}",
            out
        );
        // Without a table, after the analysis: the type of another crate is no entry.
        let out = generate_for(
            attr,
            &[],
            quote! { pub struct S { pub a: ::other::X<bool>, pub b: crate::Y } },
        );
        assert_eq!(checked_names(&out), ["bool"], "{}", out);
        assert!(!out.contains("type_leak("), "{}", out);
        // A relative type without a repeater is an error, and nothing is emitted.
        let opts: Options = syn::parse_str(attr).unwrap();
        let it: Item = syn::parse2(quote! { pub struct S { pub a: u8, pub b: Local } }).unwrap();
        assert!(generate(it, &opts, 3, &OwnedAttrs::new()).is_err());
        // No primitive name, no check: with no entry, with a table, and for a module.
        for (opts, item) in [
            (
                attr,
                quote! { pub struct S { pub a: crate::X, pub b: ::std::string::String } },
            ),
            (
                attr,
                quote! { pub struct S { pub a: ::other::X, pub b: crate::Y } },
            ),
            (repeater, quote! { pub struct S { pub a: Local } }),
            (attr, quote! { pub struct S; }),
            (attr, quote! { pub mod m { pub struct S(u8); } }),
            // Not copied as written: `u8` is a relative type for `allow_primitive = false`, and the
            // repeater carries it.
            (
                "announce = ::l::announce, allow_primitive = false, repeater = crate::__repeater",
                quote! { pub struct S { pub a: u8 } },
            ),
        ] {
            let out = generate_for(opts, &[], item.clone());
            assert!(!out.contains("__type_leak_assert"), "{}: {}", item, out);
        }
    }

    #[test]
    fn a_failure_is_an_error_at_the_definition() {
        let attempt = |opts: &str, item: TokenStream| {
            let opts: Options =
                syn::parse_str(&format!("announce = ::l::announce, {}", opts)).unwrap();
            generate(syn::parse2(item).unwrap(), &opts, 3, &OwnedAttrs::new())
        };
        let local = || quote! { pub struct S { pub a: Local } };
        // One error for all the types that need a repeater, with what the definer can do.
        let item = quote! { pub struct S { pub a: Local, pub b: Other } };
        let errors: Vec<String> = attempt("", item)
            .err()
            .unwrap()
            .into_iter()
            .map(|e| e.to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "add `repeater = ..` to the `#[announce]`, or write these types with absolute \
                 paths: `Local`, `Other`"
            ]
        );
        // The errors of type-leak are errors here too without a `repeater` (nothing is carried),
        // together with announce's own: a relative trait path, and a relative type.
        let item = quote! { pub struct S<T: Base> { pub a: Local, pub t: T } };
        let errors: Vec<String> = attempt("", item.clone())
            .err()
            .unwrap()
            .into_iter()
            .map(|e| e.to_string())
            .collect();
        assert_eq!(errors.len(), 2, "{:?}", errors);
        assert_eq!(
            errors[0],
            "add `repeater = ..` to the `#[announce]`, or write these types with absolute paths: \
             `Local`",
            "{:?}",
            errors
        );
        assert!(
            errors[1].starts_with("use absolute path: 'Base'"),
            "{:?}",
            errors
        );
        // With a `repeater` the item is emitted: the META carries the error of type-leak.
        let out = squash(attempt("repeater = crate::__repeater", item).unwrap());
        assert!(
            out.contains("type_leak(repeater=$crate::__repeater"),
            "{}",
            out
        );
        assert!(out.contains("@[{(Base)NotAType"), "{}", out);
        // A repeater carries the type: a table. Nothing to carry, no table.
        for (opts, item, table) in [
            ("repeater = crate::__repeater", local(), true),
            (
                "repeater = crate::__repeater",
                quote! { pub struct S { pub a: u8 } },
                true,
            ),
            (
                "",
                quote! { pub struct S { pub a: u8, pub b: ::std::vec::Vec<u8> } },
                false,
            ),
        ] {
            let out = squash(attempt(opts, item.clone()).unwrap());
            assert_eq!(
                out.contains("type_leak(repeater=$crate::__repeater"),
                table,
                "{}",
                out
            );
        }
        // A repeater on a type alias stays an error.
        assert!(attempt("repeater = crate::__repeater", quote! { pub type A = u8; }).is_err());
    }

    #[test]
    fn a_table_with_errors_gets_the_marker_of_its_id() {
        let attempt = |opts: &str, item: TokenStream| {
            let opts: Options =
                syn::parse_str(&format!("announce = ::l::announce, {}", opts)).unwrap();
            squash(generate(syn::parse2(item).unwrap(), &opts, 3, &OwnedAttrs::new()).unwrap())
        };
        // An error of type-leak in the table (a relative trait path): the private trait that
        // `REPEATER::__AnnounceProbe<id>` implements, the `id` being the one of the `type_leak(..)`
        // element. It answers with the hash of the module path, through the repeater alone.
        let out = attempt(
            "repeater = crate::__repeater",
            quote! { pub struct S<T: Base>(pub T); },
        );
        let module = "crate::__repeater::__AnnounceModule<{\
                      crate::__repeater::__announce_module_hash(\
                      crate::__repeater::__announce_module_path!())}>";
        for needle in [
            "type_leak(repeater=$crate::__repeater,id=3u64,",
            &format!(
                "#[doc(hidden)]#[allow(non_camel_case_types,dead_code)]\
                 trait__AnnounceHere_0000000000000003{{fn__announce_ctx(self)->{module};}}\
                 impl__AnnounceHere_0000000000000003for\
                 crate::__repeater::__AnnounceProbe<3u64>{{\
                 fn__announce_ctx(self)->{module}{{crate::__repeater::__AnnounceModule}}}}",
                module = module
            ),
        ] {
            assert!(out.contains(needle), "{} in {}", needle, out);
        }
        // No marker for a table without errors, or for an item without a table.
        for (opts, item) in [
            (
                "repeater = crate::__repeater",
                quote! { pub struct S { pub a: Local } },
            ),
            (
                "repeater = crate::__repeater",
                quote! { pub struct S { pub a: u8 } },
            ),
            ("", quote! { pub struct S<T: ::l::Base>(pub T); }),
            ("", quote! { pub struct S<T>(pub ::std::vec::Vec<T>); }),
        ] {
            let out = attempt(opts, item);
            assert!(!out.contains("__AnnounceHere_"), "{}", out);
        }
    }

    #[test]
    fn the_impls_of_a_table_allow_the_lint_and_are_not_in_a_block() {
        let opts: Options =
            syn::parse_str("announce = ::l::announce, repeater = crate::__repeater").unwrap();
        // An entry with `Self` and a relative trait path (the marker): the impls are items of the
        // module, as the marker is (its trait must be in scope by name there). A `const _` block
        // would not stop rustc's `non_local_definitions` in a function body (it takes what is in
        // it as written where it is), so each impl allows the lint itself.
        let item =
            quote! { pub trait Tr: Base { fn f(&self) -> Local<Self>; fn g(&self) -> Other; } };
        let out =
            squash(generate(syn::parse2(item).unwrap(), &opts, 3, &OwnedAttrs::new()).unwrap());
        let allow = "#[allow(deprecated,unknown_lints,non_local_definitions)]impl";
        assert_eq!(out.matches(allow).count(), 2, "{}", out);
        assert!(
            out.contains("trait__AnnounceHere_0000000000000003{"),
            "{}",
            out
        );
        assert!(!out.contains("const_:()"), "{}", out);
    }

    #[test]
    fn owned_attributes_stay_in_the_payload_and_the_checks_only() {
        let item = quote! {
            #[my_lib(item)]
            pub struct S { #[my_lib(skip)] #[doc = "kept"] pub a: u8, #[other] pub b: u8 }
        };
        let out = generate_for(
            "announce = ::l::announce, c::check(x)",
            &["my_lib"],
            item.clone(),
        );
        // The compiler sees the item without them (the dummy is not emitted by `announce`).
        assert!(
            out.starts_with("pubstructS{#[doc=\"kept\"]puba:u8,#[other]pubb:u8}"),
            "{}",
            out
        );
        // The payload and the check have them (once each: the macro holds one copy per
        // arm of the layout, so count the check's), but not the doc: both lose it.
        assert!(
            out.contains("c::check!{@announce_format\"2\"(x),#[my_lib(item)]pubstructS{#[my_lib(skip)]puba:u8,#[other]"),
            "{}",
            out
        );
        assert!(
            out.contains(
                "=>[c::check(x),attrs(my_lib)]{#[my_lib(item)]pubstructS{#[my_lib(skip)]puba:u8"
            ),
            "{}",
            out
        );
        assert_eq!(out.matches("#[doc=\"kept\"]").count(), 1, "{}", out);
        // `docs = true` keeps it in the payload and the check as well.
        let out = generate_for(
            "announce = ::l::announce, docs = true, c::check(x)",
            &["my_lib"],
            item.clone(),
        );
        assert!(
            out.contains(
                "c::check!{@announce_format\"2\"(x),#[my_lib(item)]pubstructS{#[my_lib(skip)]#[doc=\"kept\"]puba:u8"
            ),
            "{}",
            out
        );
        assert!(
            out.contains("=>[c::check(x),attrs(my_lib)]{#[my_lib(item)]pubstructS{#[my_lib(skip)]#[doc=\"kept\"]"),
            "{}",
            out
        );
        // No owned name: the item is the caller's to emit, and nothing is stripped.
        let out = generate_for("announce = ::l::announce", &[], item);
        assert!(out.starts_with("#[doc(hidden)]"), "{}", out);
        assert!(out.contains("=>[]{#[my_lib(item)]pubstructS"), "{}", out);
    }

    #[test]
    fn owned_attributes_are_not_in_the_copies_that_rustc_compiles() {
        let item = quote! { pub trait T { #[my_lib(m)] fn f(&self); } };
        // A mock: its copy in the `const _` block is compiled, so it has none; the payload does.
        let out = generate_for(
            "announce = ::l::announce, mock = a::T",
            &["my_lib"],
            item.clone(),
        );
        assert!(
            out.contains("const_:()={pubtraitT{fnf(&self);}};"),
            "{}",
            out
        );
        assert!(!out.contains("__announce_mock"), "{}", out);
        assert!(!out.contains("usesuper"), "{}", out);
        assert!(!out.starts_with("pubtrait"), "{}", out);
        assert!(out.contains("mock(a::T)"), "{}", out);
        assert!(
            out.contains("=>[attrs(my_lib),mock(a::T)]{pubtraitT{#[my_lib(m)]fnf(&self);}}"),
            "{}",
            out
        );
        // `emit_item = false`: nothing is emitted for rustc at all.
        let out = generate_for("emit_item = false", &["my_lib"], item.clone());
        assert!(out.starts_with("#[doc(hidden)]"), "{}", out);
    }

    #[test]
    fn a_check_or_meta_of_the_name_of_an_element_of_announce_is_refused_by_hand_too() {
        // `Options` has public fields: the options that parsing refuses are refused here too.
        let item: Item = syn::parse2(quote! { pub struct S; }).unwrap();
        let built = |name: &str| crate::options::Check {
            path: syn::parse_str(name).unwrap(),
            args: None,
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
            for opts in [as_meta, as_check] {
                let e = generate(item.clone(), &opts, 1, &OwnedAttrs::new())
                    .err()
                    .unwrap()
                    .to_string();
                assert!(
                    e.contains(&format!(
                        "`{}` is the name of an element that announce writes",
                        name
                    )),
                    "{}: {}",
                    name,
                    e
                );
            }
            // A path is the definer's own.
            let path = Options {
                metas: vec![built(&format!("my_lib::{}", name))],
                ..Options::default()
            };
            assert!(generate(item.clone(), &path, 1, &OwnedAttrs::new()).is_ok());
        }
    }

    #[test]
    fn a_failed_generate_still_gives_the_real_item() {
        let owned = OwnedAttrs::from_strs(&["my_lib"]);
        let opts = Options::default();
        // With owned names the capture derive emits the item.
        let item2: Item =
            syn::parse2(quote! { pub struct S { #[my_lib] #[cfg(a)] pub a: u8 } }).unwrap();
        let out = squash(real_item_on_error(item2.clone(), &opts, &owned));
        assert_eq!(out, "pubstructS{puba:u8}");
        // Otherwise `#[announce]` emitted it already, or nobody does.
        assert!(real_item_on_error(item2.clone(), &opts, &OwnedAttrs::new()).is_empty());
        let no_emit = Options {
            emit_item: false,
            ..Options::default()
        };
        assert!(real_item_on_error(item2, &no_emit, &owned).is_empty());
    }

    #[test]
    fn docs_are_stripped_from_the_payload_and_the_checks_not_from_the_compiled_copy() {
        let item = quote! {
            /// the item
            #[my_lib(item)]
            pub struct S {
                /// a field
                pub a: u8,
            }
        };
        // A mock: the copy in the `const _` block that rustc compiles keeps its docs, the
        // payload and the check do not.
        let out = generate_for(
            "announce = ::l::announce, mock = a::S, c::check",
            &[],
            item.clone(),
        );
        let copy = out.split("unused_variables)]const_:()={").nth(1).unwrap();
        assert!(
            copy.starts_with(
                "#[doc=\"theitem\"]#[my_lib(item)]pubstructS{#[doc=\"afield\"]puba:u8,}};"
            ),
            "{}",
            copy
        );
        assert!(
            out.contains("c::check!{@announce_format\"2\"(),#[my_lib(item)]pubstructS{puba:u8,}}"),
            "{}",
            out
        );
        assert!(
            out.contains("=>[c::check,mock(a::S)]{#[my_lib(item)]pubstructS{puba:u8,}}"),
            "{}",
            out
        );
        assert_eq!(out.matches("theitem").count(), 1, "{}", out);
        // `docs = true`: the payload has them too.
        let out = generate_for(
            "announce = ::l::announce, mock = a::S, docs = true",
            &[],
            item,
        );
        assert!(
            out.contains("=>[mock(a::S)]{#[doc=\"theitem\"]#[my_lib(item)]pubstructS{#[doc=\"afield\"]puba:u8,}}"),
            "{}",
            out
        );
    }

    #[test]
    fn the_announce_impl_leaves_out_the_attributes_of_the_parameters() {
        let opts = Options::default();
        let (prep, _, _) = prepared(
            quote! { pub struct S<#[cfg(a)] #[doc = "t"] #[my_lib] T, 'a, #[cfg(b)] const N: usize>(T); },
            "",
            &["my_lib"],
        );
        let out = squash(marker_impl(&prep.item, &opts));
        assert!(out.ends_with("forS<'a,T,N>{}"), "{}", out);
        // The attributes of the parameters are gone; the impl has its own.
        assert_eq!(
            out,
            "#[allow(deprecated,single_use_lifetimes)]impl<'a,T,constN:usize>::announce::AnnounceforS<'a,T,N>{}"
        );
    }

    #[test]
    fn the_announce_impls_allow_what_they_name_and_copy() {
        // The impl names the item, which may be `#[deprecated]`, and copies its lifetimes, which
        // the allow-by-default `single_use_lifetimes` flags when each is used once.
        let opts: Options = syn::parse_quote!(announce = ::l::announce);
        for (item, want) in [
            (
                quote! { pub struct S<'a, T>(&'a T); },
                "#[allow(deprecated,single_use_lifetimes)]impl<'a,T>::l::announce::AnnounceforS<'a,T>{}",
            ),
            (
                quote! { pub enum E { A } },
                "#[allow(deprecated,single_use_lifetimes)]impl::l::announce::AnnounceforE{}",
            ),
            (
                quote! { pub union U { a: u8 } },
                "#[allow(deprecated,single_use_lifetimes)]impl::l::announce::AnnounceforU{}",
            ),
            (
                quote! { pub trait Tr { fn f(&self); } },
                "#[allow(deprecated)]impl::l::announce::AnnouncefordynTr{}",
            ),
        ] {
            let (prep, _, _) = prepared(item, "", &[]);
            let out = squash(marker_impl(&prep.item, &opts));
            assert_eq!(out, want);
        }
    }

    /// The test of the version before the item was parsed once: tokens of the
    /// pieces of the signature (`mentions`), which `trait_is_simple_dyn` replaces
    /// by a walk of the tree.
    fn reference_simple_dyn(t: &syn::ItemTrait) -> bool {
        fn mentions(ts: TokenStream, word: &str) -> bool {
            ts.into_iter().any(|tt| match tt {
                TokenTree::Ident(i) => i == word,
                TokenTree::Group(g) => mentions(g.stream(), word),
                _ => false,
            })
        }
        let mentions_self = |ts: TokenStream| mentions(ts, "Self");
        if !t.generics.params.is_empty()
            || t.generics.where_clause.is_some()
            || t.auto_token.is_some()
        {
            return false;
        }
        let supers_ok = t.supertraits.iter().all(|b| match b {
            syn::TypeParamBound::Lifetime(_) => true,
            syn::TypeParamBound::Trait(tb) => {
                let p = tb.path.to_token_stream().to_string().replace(' ', "");
                tb.lifetimes.is_none()
                    && matches!(
                        p.trim_start_matches("::"),
                        "core::marker::Send"
                            | "core::marker::Sync"
                            | "std::marker::Send"
                            | "std::marker::Sync"
                    )
            }
            _ => false,
        });
        if !supers_ok {
            return false;
        }
        t.items.iter().all(|ti| match ti {
            syn::TraitItem::Fn(f) => {
                let sig = &f.sig;
                let receiver_ok = matches!(
                    sig.inputs.first(),
                    Some(syn::FnArg::Receiver(r)) if r.reference.is_some() && r.colon_token.is_none()
                );
                receiver_ok
                    && sig.asyncness.is_none()
                    && sig
                        .generics
                        .params
                        .iter()
                        .all(|p| matches!(p, syn::GenericParam::Lifetime(_)))
                    && sig.generics.where_clause.is_none()
                    && sig
                        .inputs
                        .iter()
                        .skip(1)
                        .all(|a| !mentions_self(a.to_token_stream()))
                    && !mentions_self(sig.output.to_token_stream())
                    && !mentions(sig.to_token_stream(), "impl")
            }
            _ => false,
        })
    }

    #[test]
    fn simple_dyn_is_what_it_was() {
        let traits = [
            "pub trait T { fn f(&self); }",
            "pub trait T { fn f(&self) -> u8; fn g(&mut self, x: &u8) -> &u8; }",
            "/// doc\n pub trait T { /// m\n #[inline] fn f(&self, #[a] x: u8); }",
            "trait T { fn f(&'static self); fn g<'a>(&'a self, x: &'a u8) -> &'a u8; }",
            "trait T: ::core::marker::Send + ::std::marker::Sync + 'static { fn f(&self); }",
            "trait T: Send { fn f(&self); }",
            "trait T: Base { fn f(&self); }",
            "trait T<'a> { fn f(&self); }",
            "trait T<X> { fn f(&self); }",
            "trait T where u8: Copy { fn f(&self); }",
            "unsafe trait T { fn f(&self); }",
            "trait T { fn f(&self, x: Self); }",
            "trait T { fn f(&self) -> Self; }",
            "trait T { fn f(&self) -> Option<Self>; }",
            "trait T { fn f(&self, x: m!(Self)); }",
            "trait T { fn f(&self, x: m!(y)); }",
            "trait T { fn f(&self, #[a(Self)] x: u8); }",
            "trait T { fn f(&self, #[a(impl)] x: u8); }",
            "trait T { fn f(&self, #[cfg(Self)] x: u8); }",
            "trait T { fn f(&self, #[cfg(impl)] x: u8); }",
            "trait T { fn f(&self, x: impl Debug); }",
            "trait T { fn f(&self) -> impl Debug; }",
            "trait T { fn f(&self, x: Box<impl Debug>); }",
            "trait T { fn f(&self, x: fn(Self)); }",
            "trait T { fn f(self); }",
            "trait T { fn f(self: Box<Self>); }",
            "trait T { fn f(); }",
            "trait T { fn f(&self) { let _: Self = x(); } }",
            "trait T { async fn f(&self); }",
            "trait T { fn f<U>(&self, u: U); }",
            "trait T { fn f(&self) where u8: Copy; }",
            "trait T { type A; fn f(&self); }",
            "trait T { const C: u8; }",
            "trait T { m!(); }",
            "trait T {}",
            "trait T { fn f(&self, x: [u8; 3], y: (u8, bool), z: &[u8]); }",
            "trait T { fn f(&self, Self_: u8); }",
        ];
        for src in traits {
            let item: Item = syn::parse_str(src).unwrap_or_else(|e| panic!("{}: {}", e, src));
            // The reference saw the item without its `#[cfg]`s; the code sees
            // the marked tree.
            let (stripped, _) = strip_true_cfgs(item.clone()).unwrap();
            let (stripped, marked) = match (stripped, item) {
                (Item::Trait(a), Item::Trait(b)) => (a, b),
                _ => unreachable!(),
            };
            let marked = match prepare(
                Item::Trait(marked),
                None,
                &Options::default(),
                &OwnedAttrs::new(),
            )
            .item
            {
                Item::Trait(t) => t,
                _ => unreachable!(),
            };
            assert_eq!(
                trait_is_simple_dyn(&marked),
                reference_simple_dyn(&stripped),
                "{}",
                src
            );
        }
    }
}
