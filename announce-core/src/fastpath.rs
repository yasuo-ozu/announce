//! The fast path of the type-context analysis.
//!
//! `leak::analyze` runs type-leak over the whole item, which is by far the most
//! expensive step of the `Capture` derive for an item with many methods. Most items
//! need none of it: every path in them is one that resolves everywhere, so
//! type-leak finds nothing to carry and nothing to report. [`scan`] reads
//! the item once, with a visitor that knows only the forms below, and says
//! whether that is certainly so. When it is not sure it says no, and the full
//! analysis runs as before: the scan never decides an error, and it must never
//! accept what the full analysis would reject or carry
//! (`tests/fast_path.rs` checks this, through `check_fast_path`, on the items of the
//! test suites and on random items, and the analysis checks it again on every item it
//! sees in a test build of this crate).
//!
//! # The check of the primitive names
//!
//! A primitive name that a callback copies as written (`u8`, with `allow_primitive`, and as the
//! type of a const parameter `const N: u8`) means the primitive there, and the module of the
//! definition may shadow it (`struct u8;`). type-leak's `Leaker::assertions()` is the check for
//! that, which `#[announce]` emits at the definition. An item that the scan accepts is not given
//! to type-leak, so the scan collects the same names ([`Scan::primitives`]) as it reads: each
//! once by text, in the order seen, with the span of its first occurrence. [`assertions`] writes
//! the same tokens as type-leak. `compare` checks that they are the analysis's, name for name
//! (the order may differ). Two details come from type-leak:
//!
//! - A const parameter of `str`, `f32` or `f64` adds no name: type-leak copies the type of a
//!   const parameter as written only if it can be a const generic, which these cannot on
//!   stable Rust.
//! - A const parameter that is named like a type is no primitive type (type-leak reads
//!   `u8` as that parameter), so the scan declines a type path with the name of a const
//!   parameter in scope.
//!
//! # What is accepted
//!
//! The item is a struct, enum, union, trait or type alias (a module is not
//! analysed at all), and every one of these holds, anywhere in the item that
//! type-leak reads (attributes, visibilities, default method bodies and the
//! rest of what it does not read are not scanned):
//!
//! - A type is a path, reference, raw pointer, slice, array, tuple, `!`, a
//!   parenthesised or grouped type, or a bare function pointer without `for<..>`
//!   and without a C-variadic. The output of a function pointer and of an
//!   `Fn(..) -> ..` bound has no reference without a lifetime (type-leak follows
//!   the elision of those, and leaks the pointer whole when it cannot). `impl Trait`, `dyn Trait`, `_`, a type macro, a
//!   `<T as Trait>::X` and anything `syn` does not parse are not accepted.
//! - A type path has no `<Q as ..>` and is one of
//!   - an absolute path of `std`, `core` or `alloc` (`::std::vec::Vec<T>`) or a
//!     path of `crate` (`crate::Local`), whose arguments are accepted types, in
//!     turn;
//!   - `Self` alone; and, in a trait only, `Self::A` with the one associated type
//!     `A` and no arguments (not in a type alias; never `Self::A::B`);
//!   - a type parameter of the item, of the method or of the associated type
//!     that declares the scope, alone or with one associated type (`T::Output`);
//!   - a primitive type that type-leak's rules allow (`allow_primitive`; the names are those of
//!     `Rules::primitive()`: `bool`, `char`, `str`, `u8`..`u128`, `usize`, `i8`..`i128`,
//!     `isize`, `f32`, `f64`), unless a const parameter in scope has its name
//!     (`const u8: usize`: type-leak reads it as that parameter);
//!   - a name that type-leak's rules allow as the prelude (`allow_std_prelude`: `Rules::prelude()`),
//!     with arguments that are accepted types, unless a const parameter in scope has its name
//!     (`const Vec: usize`: type-leak reads it as that parameter and carries the type).
//!
//!   The scan has no list of the names that are allowed. It asks the rules that the analysis
//!   uses (`leak::rules`; `Allow::allow` on the bare name, as a `Cause::Type`, or a
//!   `Cause::Trait` for a bound), so the two agree. Its list of primitive names
//!   ([`PRIMITIVES`]) only tells a primitive from another name, to write the check of the
//!   primitive names. A name written raw (`r#u8`), and a primitive name as a trait, are left to
//!   the analysis.
//! - A lifetime is `'static` or declared by the item, the method or the associated
//!   type that it is in; it is not `'_`.
//! - A trait bound has no `for<..>` and is a path of `std`, `core` or `alloc`
//!   with a leading `::`, a path of `crate`, a bare name that type-leak's rules allow
//!   (the prelude with `allow_std_prelude`, `Sized` among them), or a bare `?Sized`
//!   (it needs no rule), with arguments that are accepted types (an `Fn(A) -> B` bound
//!   included). It may be a lifetime bound. These are also the paths that type-leak
//!   accepts as a trait.
//! - The bounded type of a `where` predicate is a type parameter in scope or
//!   `Self`, and has no `for<..>`.
//! - A value (an array length, an enum discriminant, a const generic argument, the
//!   default of a const parameter or of an associated const) is a literal, a
//!   const parameter in scope, an absolute path of `std`, `core`, `alloc` or
//!   `crate`, `Self::X`, or a unary or binary operation or parentheses around
//!   those. These are also the paths that type-leak accepts in a value (`Self::X` only inside a
//!   type: type-leak rejects it as a discriminant or a default).
//!
//! A const parameter must have a primitive type. An associated type may have bounds
//! and a default; a method may have its own generics. Everything else is a
//! reason to run the full analysis.

use crate::options::Options;
use proc_macro2::TokenStream;
use syn::visit::Visit;
use syn::{
    Attribute, Expr, GenericArgument, GenericParam, Generics, Ident, Item, Lit, Macro, Pat, Path,
    PathArguments, Signature, TraitBound, TraitBoundModifier, TraitItem, Type, TypeParamBound,
    TypePath, Visibility, WherePredicate,
};
use template_quote::{quote, quote_spanned, ToTokens};
use type_leak::{Allow, Cause, Place, Rules};

/// What the scan finds in an item that it accepts.
pub(crate) struct Scan {
    /// The primitive names that a callback copies as written, as type-leak's
    /// `Leaker::assertions()` has them: each once by text, in the order first seen, with the
    /// span of its first occurrence.
    pub primitives: Vec<Ident>,
}

/// Whether every path in `item` certainly resolves everywhere, so that
/// type-leak would find no entry and no error, and the names that it would copy as written.
/// Independent of `repeater`: with one, the caller still needs the table, and runs the full
/// analysis.
pub(crate) fn scan(item: &Item, opts: &Options) -> Option<Scan> {
    let mut v = Fast {
        ok: true,
        rules: crate::leak::rules(opts),
        in_trait: false,
        in_alias: false,
        in_bound: 0,
        in_type: 0,
        scopes: Vec::new(),
        seen: 0,
        primitives: Vec::new(),
    };
    match item {
        // Not analysed.
        Item::Mod(_) => {
            return Some(Scan {
                primitives: v.primitives,
            })
        }
        Item::Struct(_) | Item::Enum(_) | Item::Union(_) | Item::Trait(_) | Item::Type(_) => {
            v.visit_item(item)
        }
        _ => return None,
    }
    v.ok.then(|| Scan {
        primitives: v.primitives,
    })
}

/// `Leaker::assertions()` for `names`: the check that they are the primitives in the module
/// where it is emitted. The same tokens as type-leak writes, each check at the span of its name,
/// so rustc reports a shadowed one there. Empty for no name.
pub(crate) fn assertions(names: &[Ident]) -> TokenStream {
    if names.is_empty() {
        return TokenStream::new();
    }
    let checks = names.iter().map(|ident| {
        let name = Ident::new(
            &format!("__type_leak_assert_{}_is_primitive", ident),
            ident.span(),
        );
        quote_spanned! {ident.span() =>
            fn #name(x: &#ident) -> &::core::primitive::#ident { x }
        }
    });
    quote! {
        #[allow(dead_code, non_snake_case)]
        const _: () = {
            #(#checks)*
        };
    }
}

/// The names a scope declares: type parameters, const parameters and lifetimes.
#[derive(Default)]
struct Scope {
    types: Vec<String>,
    consts: Vec<String>,
    lifetimes: Vec<String>,
}

struct Fast {
    ok: bool,
    /// The rules of the analysis (`leak::rules`): what a bare name may be.
    rules: Rules,
    in_trait: bool,
    in_alias: bool,
    /// Inside the arguments of a trait bound (a predicate of the item).
    in_bound: usize,
    /// Inside a type (not in a bound alone, nor in the value of a discriminant).
    in_type: usize,
    scopes: Vec<Scope>,
    /// The names in `primitives`, as bits (the index in [`PRIMITIVES`]), so that none is
    /// compared as text.
    seen: u32,
    /// The primitive names that are copied as written, see [`Scan::primitives`].
    primitives: Vec<Ident>,
}

pub(crate) const PRIMITIVES: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
    "i128", "isize", "f32", "f64",
];

fn is_one_of(id: &Ident, names: &[&str]) -> bool {
    names.iter().any(|n| id == n)
}

/// The index of the primitive name `id` in [`PRIMITIVES`]. A raw name (`r#u8`) is none.
fn primitive_index(id: &Ident) -> Option<usize> {
    PRIMITIVES.iter().position(|n| id == n)
}

/// Whether `id` is written raw (`r#u8`), which type-leak reads as the name without `r#`.
fn is_raw(id: &Ident) -> bool {
    id.to_string().starts_with("r#")
}

/// Whether the output of a signature has a reference without a lifetime, whose
/// lifetime is the one that elision takes from the inputs. type-leak leaks a
/// function pointer whose elision it cannot follow (when `Self` has lifetime
/// parameters, say) as a whole, and `Self` cannot be leaked; so the scan leaves
/// the signatures of function pointers and of `Fn(..)` bounds with such an output to
/// the analysis. (The methods of a trait are not affected: its `Self` is the
/// implementor.)
fn output_is_elided(output: &syn::ReturnType) -> bool {
    struct V(bool);
    impl<'ast> Visit<'ast> for V {
        fn visit_type_reference(&mut self, r: &'ast syn::TypeReference) {
            self.0 |= r.lifetime.is_none();
            syn::visit::visit_type_reference(self, r);
        }
    }
    let mut v = V(false);
    v.visit_return_type(output);
    v.0
}

fn has_arguments(p: &Path) -> bool {
    p.segments
        .iter()
        .any(|s| !matches!(s.arguments, PathArguments::None))
}

impl Fast {
    fn reject(&mut self) {
        self.ok = false;
    }

    fn with_generics(&mut self, g: &Generics, f: impl FnOnce(&mut Self)) {
        let mut scope = Scope::default();
        for p in &g.params {
            match p {
                GenericParam::Type(t) => scope.types.push(t.ident.to_string()),
                GenericParam::Const(c) => scope.consts.push(c.ident.to_string()),
                GenericParam::Lifetime(l) => scope.lifetimes.push(l.lifetime.to_string()),
            }
        }
        self.scopes.push(scope);
        f(self);
        self.scopes.pop();
    }

    /// Runs `f` with the scope of `g` reduced to its first `n` parameters.
    fn with_prefix(&mut self, g: &Generics, n: usize, f: impl FnOnce(&mut Self)) {
        let full = self.scopes.pop();
        let mut prefix = Scope::default();
        for p in g.params.iter().take(n) {
            match p {
                GenericParam::Type(t) => prefix.types.push(t.ident.to_string()),
                GenericParam::Const(c) => prefix.consts.push(c.ident.to_string()),
                GenericParam::Lifetime(l) => prefix.lifetimes.push(l.lifetime.to_string()),
            }
        }
        self.scopes.push(prefix);
        f(self);
        self.scopes.pop();
        self.scopes.extend(full);
    }

    fn is_type_param(&self, id: &Ident) -> bool {
        let name = id.to_string();
        self.scopes.iter().any(|s| s.types.contains(&name))
    }

    fn is_const_param(&self, id: &Ident) -> bool {
        let name = id.to_string();
        self.scopes.iter().any(|s| s.consts.contains(&name))
    }

    /// `::std::..`, `::core::..`, `::alloc::..` or `crate::..`, whose arguments the
    /// caller visits.
    fn is_absolute(p: &Path) -> bool {
        match (p.leading_colon.is_some(), p.segments.first()) {
            (true, Some(s)) => is_one_of(&s.ident, &["std", "core", "alloc"]),
            (false, Some(s)) => s.ident == "crate",
            _ => false,
        }
    }

    /// The arguments of the segments of a path, as types and values.
    fn visit_arguments(&mut self, p: &Path) {
        for seg in &p.segments {
            match &seg.arguments {
                PathArguments::None => {}
                PathArguments::AngleBracketed(a) => {
                    for arg in &a.args {
                        self.visit_generic_argument(arg);
                    }
                }
                PathArguments::Parenthesized(a) => {
                    if output_is_elided(&a.output) {
                        return self.reject();
                    }
                    for ty in &a.inputs {
                        self.visit_type(ty);
                    }
                    self.visit_return_type(&a.output);
                }
            }
        }
    }

    /// Whether the rules of the analysis allow the bare name `id` as a type, or as the trait of
    /// a bound: the question that type-leak asks of them, at no special place.
    fn allows(&self, id: &Ident, bound: bool) -> bool {
        let path = Path::from(id.clone());
        let cause = if bound {
            Cause::Trait(path)
        } else {
            Cause::Type(Type::Path(TypePath { qself: None, path }))
        };
        self.rules.allow(&cause, Place::default())
    }

    /// Whether `ty` is a path to a primitive type that the rules allow (`allow_primitive`),
    /// the only type of a const parameter that is accepted. `Some` with its index in
    /// [`PRIMITIVES`].
    fn primitive(&self, p: &Path) -> Option<usize> {
        if p.leading_colon.is_none() && p.segments.len() == 1 && p.segments[0].arguments.is_empty()
        {
            let id = &p.segments[0].ident;
            let index = primitive_index(id)?;
            self.allows(id, false).then(|| index)
        } else {
            None
        }
    }

    /// Notes that the primitive name `index` of [`PRIMITIVES`], written as `ident`, is copied as
    /// written.
    fn note(&mut self, index: usize, ident: &Ident) {
        if self.seen & (1 << index) == 0 {
            self.seen |= 1 << index;
            self.primitives.push(ident.clone());
        }
    }

    fn type_path(&mut self, p: &Path) {
        let first = match p.segments.first() {
            Some(s) => s,
            None => return self.reject(),
        };
        let n = p.segments.len();
        if Self::is_absolute(p) {
            return self.visit_arguments(p);
        }
        if p.leading_colon.is_some() {
            return self.reject();
        }
        // `Self`, `Self::A`; not in a bound (type-leak follows the environment of the
        // item through them and can find a cycle).
        if first.ident == "Self" {
            let ok = !self.in_alias
                && self.in_bound == 0
                && first.arguments.is_empty()
                && (n == 1 || (n == 2 && self.in_trait && p.segments[1].arguments.is_empty()));
            if !ok {
                self.reject();
            }
            return;
        }
        // `T`, `T::Output` (not in a bound); a type parameter takes no arguments.
        if self.is_type_param(&first.ident) {
            let ok = first.arguments.is_empty()
                && (n == 1 || (n == 2 && self.in_bound == 0 && p.segments[1].arguments.is_empty()));
            if !ok {
                self.reject();
            }
            return;
        }
        if n != 1 {
            return self.reject();
        }
        // A const parameter that is named like a type (`const u8: usize`, `const Vec: usize`):
        // type-leak reads the name as a generic and not as the type it is in the type
        // namespace (it is no primitive to check, and no prelude name), so the analysis decides.
        if self.is_const_param(&first.ident) {
            return self.reject();
        }
        // A bare name: the rules of the analysis say whether it is allowed (a primitive with
        // `allow_primitive`, a prelude name with `allow_std_prelude`).
        if is_raw(&first.ident) || !self.allows(&first.ident, false) {
            return self.reject();
        }
        match primitive_index(&first.ident) {
            Some(index) if first.arguments.is_empty() => self.note(index, &first.ident),
            Some(_) => self.reject(),
            None => self.visit_arguments(p),
        }
    }

    /// A value: an array length, a discriminant, a const argument, a default.
    fn value(&mut self, e: &Expr) {
        match e {
            Expr::Lit(l) => {
                if !l.attrs.is_empty() || matches!(l.lit, Lit::Verbatim(_)) {
                    self.reject()
                }
            }
            Expr::Path(p) => {
                let path = &p.path;
                let ok = p.qself.is_none()
                    && p.attrs.is_empty()
                    && !has_arguments(path)
                    && match path.segments.first() {
                        None => false,
                        Some(first) => {
                            Self::is_absolute(path)
                                || (path.leading_colon.is_none()
                                    && first.ident == "Self"
                                    && path.segments.len() > 1
                                    && self.in_type > 0
                                    && !self.in_alias)
                                || (path.leading_colon.is_none()
                                    && path.segments.len() == 1
                                    && self.is_const_param(&first.ident))
                        }
                    };
                if !ok {
                    self.reject()
                }
            }
            Expr::Paren(p) => self.value(&p.expr),
            Expr::Group(g) => self.value(&g.expr),
            Expr::Unary(u) => self.value(&u.expr),
            Expr::Binary(b) => {
                self.value(&b.left);
                self.value(&b.right);
            }
            _ => self.reject(),
        }
    }

    /// A bound: a trait path (the modifier `?` on a bare `Sized` only) or a lifetime.
    fn bound(&mut self, b: &TraitBound) {
        if b.lifetimes.is_some() {
            return self.reject();
        }
        let p = &b.path;
        let bare = p.leading_colon.is_none() && p.segments.len() == 1;
        match b.modifier {
            TraitBoundModifier::None => {}
            // A bare `?Sized` needs no rule of type-leak.
            TraitBoundModifier::Maybe(_) => {
                if !(bare && p.segments[0].ident == "Sized" && p.segments[0].arguments.is_empty()) {
                    self.reject();
                }
                return;
            }
            #[allow(unreachable_patterns)]
            _ => return self.reject(),
        }
        if Self::is_absolute(p) {
            return self.bound_arguments(p);
        }
        // A bare name (`Clone`, `Sized`): the rules of the analysis decide. A primitive name is
        // no trait, and type-leak checks it like the primitive type that it is, so it is left to
        // the analysis, as a raw name is.
        match p.segments.first() {
            Some(seg)
                if bare
                    && !is_raw(&seg.ident)
                    && primitive_index(&seg.ident).is_none()
                    && self.allows(&seg.ident, true) =>
            {
                self.bound_arguments(p)
            }
            _ => self.reject(),
        }
    }

    /// The arguments of a bound: types and values that are part of a predicate of the
    /// item.
    fn bound_arguments(&mut self, p: &Path) {
        self.in_bound += 1;
        self.visit_arguments(p);
        self.in_bound -= 1;
    }
}

impl<'ast> Visit<'ast> for Fast {
    // Not read by type-leak.
    fn visit_attribute(&mut self, _: &'ast Attribute) {}

    fn visit_visibility(&mut self, v: &'ast Visibility) {
        if let Visibility::Restricted(r) = v {
            if r.in_token.is_some() {
                self.reject();
            }
        }
    }

    fn visit_item_struct(&mut self, i: &'ast syn::ItemStruct) {
        self.with_generics(&i.generics, |s| syn::visit::visit_item_struct(s, i))
    }

    fn visit_item_enum(&mut self, i: &'ast syn::ItemEnum) {
        self.with_generics(&i.generics, |s| syn::visit::visit_item_enum(s, i))
    }

    fn visit_item_union(&mut self, i: &'ast syn::ItemUnion) {
        self.with_generics(&i.generics, |s| syn::visit::visit_item_union(s, i))
    }

    fn visit_item_trait(&mut self, i: &'ast syn::ItemTrait) {
        self.in_trait = true;
        self.with_generics(&i.generics, |s| syn::visit::visit_item_trait(s, i));
        self.in_trait = false;
    }

    fn visit_item_type(&mut self, i: &'ast syn::ItemType) {
        self.in_alias = true;
        self.with_generics(&i.generics, |s| syn::visit::visit_item_type(s, i));
        self.in_alias = false;
    }

    fn visit_trait_item(&mut self, i: &'ast TraitItem) {
        match i {
            TraitItem::Fn(_) | TraitItem::Type(_) | TraitItem::Const(_) => {
                syn::visit::visit_trait_item(self, i)
            }
            _ => self.reject(),
        }
    }

    fn visit_trait_item_type(&mut self, i: &'ast syn::TraitItemType) {
        self.with_generics(&i.generics, |s| syn::visit::visit_trait_item_type(s, i))
    }

    fn visit_trait_item_const(&mut self, i: &'ast syn::TraitItemConst) {
        self.with_generics(&i.generics, |s| {
            s.visit_generics(&i.generics);
            s.visit_type(&i.ty);
            if let Some((_, e)) = &i.default {
                s.value(e);
            }
        })
    }

    fn visit_signature(&mut self, i: &'ast Signature) {
        if i.variadic.is_some() || i.asyncness.is_some() {
            return self.reject();
        }
        self.with_generics(&i.generics, |s| syn::visit::visit_signature(s, i))
    }

    // The bodies of provided methods are not analysed.
    fn visit_block(&mut self, _: &'ast syn::Block) {}

    fn visit_pat(&mut self, p: &'ast Pat) {
        if !matches!(p, Pat::Ident(_) | Pat::Wild(_)) {
            self.reject();
        }
    }

    fn visit_variant(&mut self, v: &'ast syn::Variant) {
        if let Some((_, e)) = &v.discriminant {
            self.value(e);
        }
        self.visit_fields(&v.fields);
    }

    /// The bounds see all the parameters; the default of a parameter sees the
    /// ones before it only (type-leak reads each default alone, with those).
    fn visit_generics(&mut self, g: &'ast Generics) {
        for (i, p) in g.params.iter().enumerate() {
            match p {
                GenericParam::Lifetime(l) => {
                    self.visit_lifetime(&l.lifetime);
                    for b in &l.bounds {
                        self.visit_lifetime(b);
                    }
                }
                GenericParam::Type(t) => {
                    for b in &t.bounds {
                        self.visit_type_param_bound(b);
                    }
                    if let Some(d) = &t.default {
                        self.with_prefix(g, i, |s| s.visit_type(d));
                    }
                }
                GenericParam::Const(c) => {
                    match &c.ty {
                        Type::Path(t) if t.qself.is_none() => match self.primitive(&t.path) {
                            // type-leak copies the type of a const parameter as written if it
                            // can be one on stable Rust, and `str`, `f32` and `f64` cannot.
                            Some(index) => {
                                if !matches!(PRIMITIVES[index], "str" | "f32" | "f64") {
                                    self.note(index, &t.path.segments[0].ident);
                                }
                            }
                            None => self.reject(),
                        },
                        _ => self.reject(),
                    }
                    if let Some(e) = &c.default {
                        self.with_prefix(g, i, |s| s.value(e));
                    }
                }
            }
        }
        if let Some(w) = &g.where_clause {
            self.visit_where_clause(w);
        }
    }

    fn visit_type(&mut self, ty: &'ast Type) {
        self.in_type += 1;
        match ty {
            Type::Path(t) => {
                if t.qself.is_some() {
                    self.reject();
                } else {
                    self.type_path(&t.path);
                }
            }
            Type::Array(a) => {
                self.visit_type(&a.elem);
                self.value(&a.len);
            }
            Type::BareFn(f) => {
                if f.lifetimes.is_some() || f.variadic.is_some() || output_is_elided(&f.output) {
                    self.reject();
                } else {
                    for arg in &f.inputs {
                        self.visit_type(&arg.ty);
                    }
                    self.visit_return_type(&f.output);
                }
            }
            Type::Reference(r) => {
                if let Some(l) = &r.lifetime {
                    self.visit_lifetime(l);
                }
                self.visit_type(&r.elem);
            }
            Type::Ptr(p) => self.visit_type(&p.elem),
            Type::Slice(s) => self.visit_type(&s.elem),
            Type::Paren(p) => self.visit_type(&p.elem),
            Type::Group(g) => self.visit_type(&g.elem),
            Type::Tuple(t) => {
                for e in &t.elems {
                    self.visit_type(e);
                }
            }
            Type::Never(_) => {}
            // `impl Trait`, `dyn Trait`, `_`, a type macro, anything else.
            _ => self.reject(),
        }
        self.in_type -= 1;
    }

    fn visit_generic_argument(&mut self, a: &'ast GenericArgument) {
        match a {
            GenericArgument::Lifetime(l) => self.visit_lifetime(l),
            GenericArgument::Type(t) => self.visit_type(t),
            GenericArgument::Const(e) => self.value(e),
            GenericArgument::AssocType(a) => {
                if a.generics.is_some() {
                    return self.reject();
                }
                self.visit_type(&a.ty);
            }
            _ => self.reject(),
        }
    }

    fn visit_lifetime(&mut self, l: &'ast syn::Lifetime) {
        // `'_` is elided, `'static` is everywhere; any other lifetime must be
        // declared by the item, the method or the associated type (type-leak
        // takes an undeclared one for a path that is relative).
        if l.ident == "_" {
            return self.reject();
        }
        if l.ident != "static" {
            let name = l.to_string();
            if !self.scopes.iter().any(|s| s.lifetimes.contains(&name)) {
                self.reject();
            }
        }
    }

    fn visit_type_param_bound(&mut self, b: &'ast TypeParamBound) {
        match b {
            TypeParamBound::Trait(t) => self.bound(t),
            TypeParamBound::Lifetime(l) => self.visit_lifetime(l),
            _ => self.reject(),
        }
    }

    fn visit_where_predicate(&mut self, p: &'ast WherePredicate) {
        match p {
            WherePredicate::Type(t) => {
                if t.lifetimes.is_some() {
                    return self.reject();
                }
                let bounded_ok = match &t.bounded_ty {
                    Type::Path(tp) if tp.qself.is_none() && tp.path.segments.len() == 1 => {
                        let seg = &tp.path.segments[0];
                        tp.path.leading_colon.is_none()
                            && seg.arguments.is_empty()
                            && ((seg.ident == "Self" && !self.in_alias)
                                || self.is_type_param(&seg.ident))
                    }
                    _ => false,
                };
                if !bounded_ok {
                    return self.reject();
                }
                for b in &t.bounds {
                    self.visit_type_param_bound(b);
                }
            }
            WherePredicate::Lifetime(_) => {}
            _ => self.reject(),
        }
    }

    // Anything below that is not handled above is not a form this scan knows.
    fn visit_path(&mut self, _: &'ast Path) {
        self.reject();
    }

    fn visit_expr(&mut self, _: &'ast Expr) {
        self.reject();
    }

    fn visit_macro(&mut self, _: &'ast Macro) {
        self.reject();
    }
}

/// A check (`Leaker::assertions()`, or [`assertions`]) as what its order does not change: the
/// head of the `const`, and each function as text, sorted.
fn check_parts(check: &TokenStream) -> Result<Vec<String>, String> {
    if check.is_empty() {
        return Ok(Vec::new());
    }
    let c: syn::ItemConst =
        syn::parse2(check.clone()).map_err(|e| format!("not a check ({}): {}", e, check))?;
    let stmts = match &*c.expr {
        Expr::Block(b) => &b.block.stmts,
        _ => return Err(format!("not a check: {}", check)),
    };
    let mut parts: Vec<String> = stmts
        .iter()
        .map(|s| s.to_token_stream().to_string())
        .collect();
    parts.sort();
    let attrs: Vec<String> = c
        .attrs
        .iter()
        .map(|a| a.to_token_stream().to_string())
        .collect();
    parts.insert(
        0,
        format!(
            "{} const {} : {}",
            attrs.join(" "),
            c.ident,
            c.ty.to_token_stream()
        ),
    );
    Ok(parts)
}

/// What [`scan`] says of `item`, checked against `result`, the full analysis of
/// the same item: an item that is accepted must have no entry and no error, and the check of
/// the primitive names is the analysis's (the same names; the order may differ).
/// `Ok(accepted)` when they agree; `Err` with a message when the fast path accepted an
/// item that the analysis needs an entry for or rejects, or whose check differs.
pub(crate) fn compare(
    item: &Item,
    opts: &Options,
    result: &Option<crate::leak::Analysis>,
) -> Result<bool, String> {
    let scan = match scan(item, opts) {
        Some(scan) => scan,
        None => return Ok(false),
    };
    if let Some(analysis) = result {
        if let Some((ix, ty, _)) = analysis.entries().next() {
            return Err(format!(
                "the fast path accepted an item whose analysis needs entry {}: {}\n{}",
                ix,
                ty.to_token_stream(),
                item.to_token_stream()
            ));
        }
        if let Some(e) = analysis.result.errors().first() {
            return Err(format!(
                "the fast path accepted an item that the analysis rejects: {}\n{}",
                e,
                item.to_token_stream()
            ));
        }
    }
    // An item that is not analysed (a module) has no check.
    let wanted = result
        .as_ref()
        .map_or_else(TokenStream::new, |a| a.assertions.clone());
    let written = assertions(&scan.primitives);
    if check_parts(&written)? != check_parts(&wanted)? {
        return Err(format!(
            "the fast path checks other primitive names than the analysis does:\n  fast: {}\n  full: {}\n{}",
            written,
            wanted,
            item.to_token_stream()
        ));
    }
    Ok(true)
}

/// In a test build, the full analysis checks every answer of [`scan`] that it
/// is given the item for (`leak::analyze`), with [`compare`].
#[cfg(test)]
pub(crate) fn check_analysis(item: &Item, opts: &Options, result: &Option<crate::leak::Analysis>) {
    if let Err(message) = compare(item, opts, result) {
        panic!("{}", message);
    }
}

/// The analysis of an item that the fast path accepted, in a test build, to
/// check the answer (see [`check_analysis`]).
#[cfg(test)]
pub(crate) fn assert_agrees(item: &Item, opts: &Options) {
    let _ = crate::leak::analyze(item, opts);
}
