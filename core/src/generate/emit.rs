//! What the capture derive emits for an item, [`emit`]: the trampoline, the `Announce`
//! impl and the rest.

use super::arms::trampoline_with;
use super::{compiled, ident_vis, Pass, Prepared, CFG, CUT_CFG, DOC};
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
/// The check of `Entry::same_context_check` (see the `same_context` module) calls the method on
/// that probe. Emitted for an item whose table has errors of type-leak.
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

/// Emits everything for a [`Prepared`] item. The steps are timed by `t` (the caller has ended
/// the step of `prepare`).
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

    // See `leak::table`: the table, or the errors at the definition. A table with errors of
    // type-leak also gets the marker that `Entry::same_context_check` looks for, and every item
    // that type-leak analyses gets the check of the primitive names (`Leaker::assertions()`).
    let outcome = crate::leak::table(item, opts, random)?;
    let assertions = outcome.assertions;
    let (leak_impls, leak_meta) = (outcome.impls, outcome.meta);
    let here = match &opts.repeater {
        Some(repeater) if outcome.has_errors => here_marker(repeater, random),
        _ => TokenStream::new(),
    };
    t.step("analysis");
    // What callbacks get: the item without its `#[cfg]`s and its docs (unless `docs = true`),
    // made together with the escapes in the pass that counts the tokens.
    let payload = (
        &prep.printed,
        Pass {
            cut: CFG | DOC,
            watch: prep.found.any(),
            escape: true,
            krate: true,
        },
    );
    let tramp = trampoline_with(&ident, &vis, opts, owned, random, payload, leak_meta, t);

    Ok(quote! {
        #real_item
        #tramp
        #leak_impls
        #assertions
        #here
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
    /// `owned` are the attribute names that the checks own. The payload gets the item with those
    /// attributes, since callbacks read them. The copies that rustc compiles lose them: the real
    /// item (which this emits, instead of `#[announce]`, whenever there is anything to remove)
    /// and the copy of a `mock`.
    ///
    /// The payload also loses the string doc attributes, unless `opts.docs` is set. The copies
    /// that rustc compiles keep their docs, so rustdoc shows what the author wrote.
    fn generate(
        item: Item,
        opts: &Options,
        random: u64,
        owned: &OwnedAttrs,
    ) -> Result<TokenStream> {
        let prep = prepare(item, None, opts, owned);
        emit(&prep, opts, random, owned, &mut Timer::off())
    }

    fn generate_for(opts: &str, owned: &[&str], item: TokenStream) -> String {
        let opts: Options = syn::parse2(opts.parse().unwrap()).unwrap();
        let item: Item = syn::parse2(item).unwrap();
        squash(generate(item, &opts, 3, &OwnedAttrs::from_strs(owned)).unwrap())
    }

    #[test]
    fn the_checks_are_listed_but_not_called() {
        // The checks ran when `#[announce]` queried them: the derive lists them in `META` and
        // emits no call of them. So an item with checks has what the same `meta` entries give.
        let item = quote! {
            /// docs
            #[cfg(a)]
            #[my_lib(on_item)]
            pub struct S { #[cfg(b)] pub b: u8, #[my_lib(skip)] pub a: u8 }
        };
        let with = generate_for(
            "announce = ::l::announce, a::check(x), b::check",
            &["my_lib"],
            item.clone(),
        );
        assert!(
            !with.contains("a::check!") && !with.contains("b::check!"),
            "{}",
            with
        );
        assert!(
            with.contains("[a::check(x),b::check,attrs(my_lib)]"),
            "{}",
            with
        );
        let listed = generate_for(
            "announce = ::l::announce, meta = a::check(x), meta = b::check",
            &["my_lib"],
            item,
        );
        assert_eq!(with, listed);
        // The payload: no `#[cfg]` (the derive evaluated it), no docs, the owned attributes.
        assert!(
            with.contains("{#[my_lib(on_item)]pubstructS{pubb:u8,#[my_lib(skip)]puba:u8}}"),
            "{}",
            with
        );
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
    fn the_repeater_of_the_meta_is_a_path_of_the_defining_crate() {
        // The META is rewritten as a whole (`crate::` is `$crate::`): the repeater module is the
        // definer's, which the consumer reaches through `$crate`. The impls are items of the
        // definer's own crate, where `crate::` stays.
        let opts: Options =
            syn::parse_str("announce = ::l::announce, repeater = crate::__repeater").unwrap();
        let item = quote! { pub struct S<T, const B: bool>(pub Wrap<T, B>, pub Local); };
        let out =
            squash(generate(syn::parse2(item).unwrap(), &opts, 3, &OwnedAttrs::new()).unwrap());
        let meta_start = out.find("type_leak(").expect("the META") + "type_leak(".len();
        let meta = &out[meta_start..meta_start + out[meta_start..].find(")]{").unwrap()];
        assert!(
            meta.starts_with("repeater=$crate::__repeater,id=3u64,context="),
            "{}",
            meta
        );
        // The types of the entries are in the META, in the repeater of the definer's crate.
        assert!(
            meta.contains("types=[0=><()as$crate::__repeater::Repeater"),
            "{}",
            meta
        );
        // No `crate::` is left that is not `$crate::`.
        assert_eq!(
            meta.matches("crate::").count(),
            meta.matches("$crate::").count(),
            "{}",
            meta
        );
        assert!(
            out.contains("impl<T,constB:bool>crate::__repeater::Repeater"),
            "{}",
            out
        );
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
    fn the_announce_impl_leaves_out_the_attributes_of_the_parameters() {
        let opts = Options::default();
        let (prep, _, _) = prepared(
            quote! { pub struct S<#[cfg(a)] #[doc = "t"] #[my_lib] T, 'a, #[cfg(b)] const N: usize>(T); },
            "",
            &["my_lib"],
        );
        let out = squash(marker_impl(&prep.item, &opts));
        assert!(out.ends_with("forS<'a,T,N>{}"), "{}", out);
        assert_eq!(
            out,
            "#[allow(deprecated,single_use_lifetimes)]impl<'a,T,constN:usize>::announce::AnnounceforS<'a,T,N>{}"
        );
    }

    /// The reference for `trait_is_simple_dyn`: it looks at the tokens of the pieces of the
    /// signature (`mentions`), where `trait_is_simple_dyn` walks the tree.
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
