//! What `#[announce]` does with the types of a definition: the analysis, its errors, the
//! META of the entry, the repeater impls and the check of the primitive names.
//!
//! `announce::machinery::announce` does not run the analysis. For an item with no other
//! attribute that could expand it returns the item and a hidden `#[derive(Capture)]` on a
//! dummy enum that holds a copy of the item, and the analysis runs when rustc expands that
//! derive (`announce_core::capture`). So `analyse` does what rustc does: the attribute
//! (`try_announce`), then the derive (`capture`) on the dummy, and reads the answer from the
//! tokens that come out. It uses only the entry points that `announce-macros` calls, which
//! are at the crate root.
//!
//! These tests are about announce, not about type-leak: which types are entries, which names
//! are relative and what the prelude holds are type-leak's (the tests of type-leak have them).
//! Here are the mapping of the options to type-leak's rules, the errors at the definition and
//! their layout, the META, the repeater impls, the check of the primitive names and
//! `Entry::same_context_check`. The smoke tests run many items through the same path and check
//! what has to hold for any item, with no expected verdict.
//!
//! The smoke tests take three knobs from the environment:
//! `ANNOUNCE_ANALYSIS_ITEMS` (the number of random items, 200), `ANNOUNCE_ANALYSIS_SEED`
//! (XORed into the seed, 0) and `ANNOUNCE_ANALYSIS_ALL_OPTIONS` (if set, every item runs
//! under the 8 combinations of options). A hunt for violations is
//! `ANNOUNCE_ANALYSIS_ITEMS=1200 ANNOUNCE_ANALYSIS_ALL_OPTIONS=1 cargo test -p announce-core
//! --test analysis`.

use announce_core::format::{Input, TypeLeak};
use announce_core::{capture, try_announce};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;
use syn::Item;
use template_quote::{quote, ToTokens};

// ---- the harness -------------------------------------------------------

/// The names that the check of the primitive names may hold.
const PRIMITIVES: &[&str] = &[
    "bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64",
    "u128", "usize", "f32", "f64",
];

/// The error at the definition of announce itself, one at each type of an item without a
/// `repeater` that needs one: ``announce: `TYPE` `` and this sentence, then what the definer can
/// do ([`FIX`], or [`FIX_ALIAS`] for a type alias, which takes no `repeater`).
const REASON: &str =
    "` is relative to this crate, so it may not resolve where a callback copies the item";

/// What the definer can do, for a struct, enum, union and trait.
const FIX: &str = ": write it with an absolute path, or add `repeater = crate::__repeater` to the \
                   `#[announce]` (define the module with \
                   `announce::define_repeater!(crate::__repeater)`)";

/// The same for a type alias, which takes no `repeater`.
const FIX_ALIAS: &str = ", and a type alias takes no `repeater`: write it with an absolute path";

/// The error of announce for the type `ty`.
fn own_text(ty: &str, alias: bool) -> String {
    format!(
        "announce: `{}{}{}",
        ty,
        REASON,
        if alias { FIX_ALIAS } else { FIX }
    )
}

/// What the attribute and the derive made of an item.
#[derive(Default)]
struct Answer {
    /// The error of `try_announce` or of `capture`: option, kind or syntax errors.
    refused: Option<String>,
    /// The messages of the `compile_error!`s at the top of `capture`'s output. (The arms of the
    /// trampoline hold two of their own: they do not count.)
    errors: Vec<String>,
    /// Whether the trampoline is there.
    trampoline: bool,
    /// The `type_leak(..)` element of the META of the trampoline's entry, read back.
    meta: Option<Result<TypeLeak, String>>,
    /// The entry as a callback gets it: `a::S! => [META] { ITEM }`.
    entry: Option<TokenStream>,
    /// The names of the primitive check, in the order of the output; `None` without the item.
    checked: Option<Vec<String>>,
    /// The number of `const _` items of the primitive check.
    check_items: usize,
    /// The fns of the check that are not `fn __type_leak_assert_N_is_primitive(x: &N) -> ..`.
    bad_check: Vec<String>,
    /// The number of impls that are neither the `Announce` impl nor the marker's.
    repeater_impls: usize,
    /// The text of those impls.
    impl_texts: Vec<String>,
    /// Whether the marker trait `__AnnounceHere_*` is there.
    marker: bool,
    /// The id in the `__AnnounceProbe<ID>` that the marker is implemented for.
    marker_id: Option<u64>,
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let meta = match &self.meta {
            None => "none".to_string(),
            Some(Err(e)) => format!("unreadable ({})", e),
            Some(Ok(t)) => format!(
                "{} entries {:?}, {} errors",
                entries(t).len(),
                entries(t),
                t.referrer.errors().len()
            ),
        };
        write!(
            f,
            "Answer {{ refused: {:?}, errors: {:?}, trampoline: {}, meta: {}, check: {:?} in {} items (malformed: {:?}), impls: {:?}, marker: {} {:?}, entry: {} }}",
            self.refused,
            self.errors,
            self.trampoline,
            meta,
            self.checked,
            self.check_items,
            self.bad_check,
            self.impl_texts,
            self.marker,
            self.marker_id,
            self.entry.as_ref().map_or_else(String::new, |e| e.to_string())
        )
    }
}

/// An option combination. `repeater` is always `crate::__repeater`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Opts {
    primitive: bool,
    prelude: bool,
    repeater: bool,
}

impl Opts {
    fn new(primitive: bool, prelude: bool, repeater: bool) -> Opts {
        Opts {
            primitive,
            prelude,
            repeater,
        }
    }

    /// The options as written in the attribute, after the ones that every test sets.
    fn text(self) -> String {
        let mut v = Vec::new();
        if !self.primitive {
            v.push("allow_primitive = false");
        }
        if self.prelude {
            v.push("allow_std_prelude = true");
        }
        if self.repeater {
            v.push("repeater = crate::__repeater");
        }
        v.join(", ")
    }
}

/// The 4 combinations of `allow_primitive` and `allow_std_prelude`, with `repeater` as given.
fn four(repeater: bool) -> Vec<Opts> {
    let mut v = Vec::new();
    for (p, s) in [(true, false), (true, true), (false, false), (false, true)] {
        v.push(Opts::new(p, s, repeater));
    }
    v
}

fn all_options() -> Vec<Opts> {
    let mut v = four(false);
    v.extend(four(true));
    v
}

/// The tokens of the attribute. `layout = direct` makes the trampoline hold the entry in the
/// documented format `=> [META] { ITEM }`: `auto` holds an item of over 300 tokens as
/// `@__announce_emit [META] { ITEM }`.
fn attr(opts: &str) -> TokenStream {
    let text = if opts.is_empty() {
        "announce = ::l::announce, layout = direct".to_string()
    } else {
        format!("announce = ::l::announce, layout = direct, {}", opts)
    };
    text.parse().unwrap()
}

/// Keeps the outer attributes that cannot expand: `doc`, `repr` and `allow`. Any other one
/// (`#[derive]`, `#[cfg]`, ..) sends the item through the runner, which these tests do not
/// follow (`runner.rs` and `tests/runner.rs` do).
fn strip_outer_attrs(item: &mut Item) {
    let attrs = match item {
        Item::Struct(i) => &mut i.attrs,
        Item::Enum(i) => &mut i.attrs,
        Item::Union(i) => &mut i.attrs,
        Item::Trait(i) => &mut i.attrs,
        Item::Type(i) => &mut i.attrs,
        Item::Mod(i) => &mut i.attrs,
        _ => return,
    };
    attrs.retain(|a| {
        a.path().is_ident("doc") || a.path().is_ident("repr") || a.path().is_ident("allow")
    });
}

/// `item` with the attribute `#[announce(opts)]`, and then the derive that rustc runs.
fn analyse(opts: &str, item: TokenStream) -> Answer {
    let mut a = Answer::default();
    let out = match try_announce(attr(opts), item) {
        Ok(out) => out,
        Err(e) => {
            a.refused = Some(e.to_string());
            return a;
        }
    };
    let file: syn::File = syn::parse2(out.clone()).expect("the attribute's output parses");
    let dummy = file.items.into_iter().find_map(|it| match it {
        Item::Enum(mut e) if e.ident.to_string().starts_with("__AnnounceCap_") => {
            // rustc does not hand the derive to the derive.
            e.attrs.retain(|a| !a.path().is_ident("derive"));
            Some(e)
        }
        _ => None,
    });
    let dummy = match dummy {
        Some(d) => d,
        None => panic!("no dummy for the derive (the runner's path?): {}", out),
    };
    match capture(dummy.to_token_stream()) {
        Ok(out) => read(out, a),
        Err(e) => {
            a.refused = Some(e.to_string());
            a
        }
    }
}

fn read(out: TokenStream, mut a: Answer) -> Answer {
    let file: syn::File = match syn::parse2(out.clone()) {
        Ok(f) => f,
        Err(e) => panic!("the derive's output does not parse: {}: {}", e, out),
    };
    for it in &file.items {
        match it {
            Item::Macro(m) => {
                let last = m.mac.path.segments.last().unwrap().ident.to_string();
                if last == "compile_error" {
                    let lit: syn::LitStr = syn::parse2(m.mac.tokens.clone()).unwrap();
                    a.errors.push(lit.value());
                } else if last == "macro_rules" {
                    if let Some((meta, item)) = find_entry(m.mac.tokens.clone()) {
                        read_entry(
                            unescape_dollar_crate(meta),
                            unescape_dollar_crate(item),
                            &mut a,
                        );
                    }
                }
            }
            Item::Const(c) if c.ident == "_" => {
                if c.to_token_stream()
                    .to_string()
                    .contains("__type_leak_assert_")
                {
                    read_check(c, &mut a);
                }
            }
            Item::Trait(t) if t.ident.to_string().starts_with("__AnnounceHere_") => {
                a.marker = true;
            }
            Item::Impl(i) => match probe_id(&i.self_ty) {
                Some(id) => a.marker_id = id,
                None => {
                    let text = i.to_token_stream().to_string();
                    if !text.contains("Announce for") {
                        a.repeater_impls += 1;
                        a.impl_texts.push(text.split_whitespace().collect());
                    }
                }
            },
            _ => {}
        }
    }
    a
}

/// The entry of the trampoline: its META is read as a callback reads it.
fn read_entry(meta: TokenStream, item: TokenStream, a: &mut Answer) {
    a.trampoline = true;
    let entry = quote! { a::S! => [#meta] { #item } };
    a.meta = match syn::parse2::<Input>(quote! { [cb!] #entry }) {
        Ok(input) => match input.entries[0].type_leak() {
            Ok(Some(t)) => Some(Ok(t)),
            Ok(None) => None,
            Err(e) => Some(Err(e.to_string())),
        },
        Err(e) => Some(Err(format!("the entry does not parse: {}", e))),
    };
    a.entry = Some(entry);
}

/// The `const _` item of the primitive check: a block of
/// `fn __type_leak_assert_N_is_primitive(x: &N) -> &::core::primitive::N { x }`, `N` a primitive.
fn read_check(c: &syn::ItemConst, a: &mut Answer) {
    a.check_items += 1;
    let mut names = Vec::new();
    match &*c.expr {
        syn::Expr::Block(b) => {
            for s in &b.block.stmts {
                match s {
                    syn::Stmt::Item(Item::Fn(f)) => {
                        let id = f.sig.ident.to_string();
                        let name = id
                            .strip_prefix("__type_leak_assert_")
                            .and_then(|r| r.strip_suffix("_is_primitive"));
                        match name {
                            Some(n) => {
                                let want = format!(
                                    "fn__type_leak_assert_{0}_is_primitive(x:&{0})->&::core::primitive::{0}{{x}}",
                                    n
                                );
                                // A raw `r#u8` in the item is `x: &r#u8` here, which is fine.
                                let got = tidy(f).replace("r#", "");
                                if got != want || !PRIMITIVES.contains(&n) {
                                    a.bad_check.push(got);
                                }
                                names.push(n.to_string());
                            }
                            None => a.bad_check.push(id),
                        }
                    }
                    other => a.bad_check.push(tidy(other)),
                }
            }
        }
        other => a.bad_check.push(tidy(other)),
    }
    a.checked = Some(names);
}

/// `Some(id)` if `ty` is `..::__AnnounceProbe<IDu64>`, the type that the marker is implemented for.
fn probe_id(ty: &syn::Type) -> Option<Option<u64>> {
    let seg = match ty {
        syn::Type::Path(p) => p.path.segments.last()?,
        _ => return None,
    };
    if seg.ident != "__AnnounceProbe" {
        return None;
    }
    let id = match &seg.arguments {
        syn::PathArguments::AngleBracketed(args) => match args.args.first() {
            Some(syn::GenericArgument::Const(syn::Expr::Lit(l))) => match &l.lit {
                syn::Lit::Int(i) => i.base10_parse().ok(),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    Some(id)
}

/// The META and the item of the first `=> [META] { ITEM }` in the trampoline's arms.
fn find_entry(ts: TokenStream) -> Option<(TokenStream, TokenStream)> {
    let tts: Vec<TokenTree> = ts.into_iter().collect();
    for (i, tt) in tts.iter().enumerate() {
        if let TokenTree::Group(g) = tt {
            if let Some(found) = find_entry(g.stream()) {
                return Some(found);
            }
        }
        let end = tts.len().min(i + 4);
        if let [TokenTree::Punct(p1), TokenTree::Punct(p2), TokenTree::Group(m), TokenTree::Group(b)] =
            &tts[i..end]
        {
            if p1.as_char() == '='
                && p2.as_char() == '>'
                && m.delimiter() == Delimiter::Bracket
                && b.delimiter() == Delimiter::Brace
            {
                return Some((m.stream(), b.stream()));
            }
        }
    }
    None
}

/// `$crate` in a transcriber is the ident `crate` once the macro expands.
fn unescape_dollar_crate(ts: TokenStream) -> TokenStream {
    let tts: Vec<TokenTree> = ts.into_iter().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < tts.len() {
        match &tts[i] {
            TokenTree::Punct(p)
                if p.as_char() == '$'
                    && matches!(tts.get(i + 1), Some(TokenTree::Ident(id)) if id == "crate") =>
            {
                // Drop the `$`; the `crate` that follows stays.
            }
            TokenTree::Group(g) => {
                let mut ng =
                    proc_macro2::Group::new(g.delimiter(), unescape_dollar_crate(g.stream()));
                ng.set_span(g.span());
                out.push(TokenTree::Group(ng));
            }
            t => out.push(t.clone()),
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// The tokens as text, without whitespace.
fn tidy(ts: impl ToTokens) -> String {
    ts.to_token_stream()
        .to_string()
        .split_whitespace()
        .collect()
}

/// The entries of a table, as written.
fn entries(t: &TypeLeak) -> Vec<String> {
    t.referrer.iter().map(|(_, ty, _)| tidy(ty)).collect()
}

/// An error of announce itself at the definition (one for a type that needs a repeater, where
/// there is none). Everything else is an error of type-leak.
fn is_own(m: &str) -> bool {
    m.starts_with("announce: `") && m.contains(REASON)
}

/// The type that an error of announce's is about: the sentence for one type, then the fix (for a
/// type alias if `alias`). `None` if `m` is not that.
fn own_type(m: &str, alias: bool) -> Option<&str> {
    let fix = if alias { FIX_ALIAS } else { FIX };
    let ty = m
        .strip_prefix("announce: `")?
        .strip_suffix(fix)?
        .strip_suffix(REASON)?;
    Some(ty).filter(|ty| !ty.is_empty())
}

/// What a callback gets: `entry` as the one entry of an `Input`.
fn input_of(entry: &TokenStream) -> Input {
    syn::parse2(quote! { [cb!] #entry }).unwrap()
}

// ---- the expected answers of T1 and T2 ---------------------------------

/// An accepted item.
#[derive(Default)]
struct Acc {
    /// `Some((entries, errors))` of the META; `None`: no META.
    meta: Option<(usize, usize)>,
    /// The entries of the table, if it is to be checked.
    entries: Option<&'static [&'static str]>,
    impls: usize,
    marker: bool,
    /// The names of the primitive check; `None`: no check.
    check: Option<&'static [&'static str]>,
}

enum Want {
    Accepted(Acc),
    /// Rejected at the definition, with exactly these messages.
    Exact(Vec<String>),
    /// Rejected with this many errors of announce's, one at each type, and no other (the reason,
    /// and the fix). The type text in each is type-leak's entry: it is not pinned.
    Own(usize),
    /// Rejected with one error of type-leak's, that contains the text.
    Foreign(&'static str),
}

const U8: Option<&[&str]> = Some(&["u8"]);

/// The error of a relative type that needs a repeater.
fn cannot_name(ty: &str) -> Want {
    Want::Exact(vec![own_text(ty, false)])
}

/// Accepted with the check of `u8` and no META.
fn checked() -> Want {
    Want::Accepted(Acc {
        check: U8,
        ..Acc::default()
    })
}

/// Accepted with a META of `entries` entries and `errors` errors, and the check of `u8`.
fn table(entries: usize, errors: usize) -> Acc {
    Acc {
        meta: Some((entries, errors)),
        impls: entries,
        check: U8,
        ..Acc::default()
    }
}

/// Accepted, with nothing: no META, no impl, no check.
fn bare() -> Want {
    Want::Accepted(Acc::default())
}

fn verify(a: &Answer, want: &Want) -> Result<(), String> {
    if let Some(e) = &a.refused {
        return Err(format!("refused: {}", e));
    }
    match want {
        Want::Accepted(w) => {
            if !a.errors.is_empty() {
                return Err(format!("rejected: {:?}", a.errors));
            }
            if !a.trampoline {
                return Err("no trampoline".into());
            }
            match (&a.meta, w.meta) {
                (None, None) => {}
                (Some(Ok(t)), Some((n, e))) => {
                    let got = entries(t);
                    if (got.len(), t.referrer.errors().len()) != (n, e) {
                        return Err(format!(
                            "the META has {:?} entries and {} errors, want {:?}",
                            got,
                            t.referrer.errors().len(),
                            (n, e)
                        ));
                    }
                    if let Some(want) = w.entries {
                        if got != want {
                            return Err(format!("entries {:?}, want {:?}", got, want));
                        }
                    }
                    if a.marker && a.marker_id != Some(t.projection.id) {
                        return Err(format!(
                            "the marker is for {:?}, the META has id {}",
                            a.marker_id, t.projection.id
                        ));
                    }
                }
                (m, w) => {
                    return Err(format!(
                        "the META is {:?}, want {:?}",
                        m.as_ref().map(|r| r.is_ok()),
                        w
                    ))
                }
            }
            if a.repeater_impls != w.impls {
                return Err(format!(
                    "{} repeater impls, want {}: {:?}",
                    a.repeater_impls, w.impls, a.impl_texts
                ));
            }
            if a.marker != w.marker {
                return Err(format!("marker {}, want {}", a.marker, w.marker));
            }
            let want: Option<Vec<String>> =
                w.check.map(|c| c.iter().map(|s| s.to_string()).collect());
            if a.checked != want {
                return Err(format!("check {:?}, want {:?}", a.checked, want));
            }
            if !a.bad_check.is_empty() {
                return Err(format!("malformed check: {:?}", a.bad_check));
            }
            Ok(())
        }
        rejected => {
            if a.errors.is_empty() {
                return Err("accepted".into());
            }
            match rejected {
                Want::Exact(msgs) if &a.errors != msgs => {
                    return Err(format!("errors {:?}, want {:?}", a.errors, msgs));
                }
                Want::Own(n)
                    if a.errors.len() != *n
                        || !a.errors.iter().all(|m| own_type(m, false).is_some()) =>
                {
                    return Err(format!(
                        "want {} own errors, each at a type, with the fix: {:?}",
                        n, a.errors
                    ));
                }
                Want::Foreign(text)
                    if a.errors.len() != 1
                        || is_own(&a.errors[0])
                        || !a.errors[0].contains(text) =>
                {
                    return Err(format!(
                        "want one error of type-leak's with `{}`: {:?}",
                        text, a.errors
                    ));
                }
                _ => {}
            }
            if a.trampoline || a.check_items > 0 || a.repeater_impls > 0 || a.marker {
                return Err(format!("rejected, and yet it emits: {:?}", a));
            }
            Ok(())
        }
    }
}

fn expect(item: &str, o: Opts, want: &Want) {
    let a = analyse(&o.text(), item.parse().unwrap());
    if let Err(why) = verify(&a, want) {
        panic!("{} [{}]: {}\n{:?}", item, o.text(), why, a);
    }
}

// ---- T1 and T2 ----------------------------------------------------------

#[test]
fn every_analysed_kind_gets_the_primitive_check() {
    const ALIAS: &str =
        "`repeater` is not supported on type aliases; write the right-hand side with absolute paths";
    const MODULE: &str = "`repeater` is supported on struct, enum, union and trait items";
    let alias = || Want::Exact(vec![ALIAS.to_string()]);
    let with_table = |entries, errors| Want::Accepted(table(entries, errors));
    // (item, without `repeater`, with `repeater = crate::__repeater`)
    let rows: Vec<(&str, Want, Want)> = vec![
        ("pub struct S { pub a: u8 }", checked(), with_table(0, 0)),
        ("pub enum E { A(u8), B }", checked(), with_table(0, 0)),
        ("pub union U { pub a: u8 }", checked(), with_table(0, 0)),
        (
            "pub trait Tr { fn f(&self) -> u8; }",
            checked(),
            with_table(0, 0),
        ),
        ("pub type A = [u8; 2];", checked(), alias()),
        (
            "pub mod m { pub struct S(pub u8, pub Local); }",
            bare(),
            Want::Exact(vec![MODULE.to_string()]),
        ),
        (
            "pub struct S { pub a: u8, pub b: Local }",
            cannot_name("Local"),
            with_table(1, 0),
        ),
        (
            "pub enum E { A(u8), B(Local) }",
            cannot_name("Local"),
            with_table(1, 0),
        ),
        (
            "pub union U { pub a: u8, pub b: ::core::mem::ManuallyDrop<Local> }",
            Want::Own(1),
            with_table(1, 0),
        ),
        (
            "pub trait Tr { fn f(&self, a: Local) -> u8; }",
            cannot_name("Local"),
            with_table(1, 0),
        ),
        (
            "pub type A = (u8, Local);",
            Want::Exact(vec![own_text("Local", true)]),
            alias(),
        ),
        // A const generic of a type that is no primitive: the type that uses it is no entry, but
        // an error of type-leak's (`ConstWithoutSlot`). Without a `repeater` it is an error at the
        // definition, and with one it is carried in the table.
        (
            "pub struct S<const N: crate::Idx> { pub a: Wrap<N> }",
            Want::Foreign("Wrap<N>"),
            Want::Accepted(Acc {
                meta: Some((0, 1)),
                marker: true,
                ..Acc::default()
            }),
        ),
        // An entry that names `Self` has an impl for what `Self` means: with a `repeater` it is
        // fine, and its impl, for `()`, writes the `pub` item's type for `Self`.
        (
            "pub struct S { pub a: Local<Self>, pub b: Other<Self> }",
            Want::Own(2),
            Want::Accepted(Acc {
                meta: Some((2, 0)),
                impls: 2,
                ..Acc::default()
            }),
        ),
        (
            "pub trait Tr { fn f(&self) -> Local<Self>; }",
            Want::Own(1),
            Want::Accepted(Acc {
                meta: Some((1, 0)),
                impls: 1,
                ..Acc::default()
            }),
        ),
        (
            "pub struct S<T: Base> { pub a: u8, pub t: T }",
            Want::Foreign("Base"),
            Want::Accepted(Acc {
                marker: true,
                ..table(0, 1)
            }),
        ),
    ];
    for (item, plain, repeating) in &rows {
        expect(item, Opts::new(true, false, false), plain);
        expect(item, Opts::new(true, false, true), repeating);
    }
}

#[test]
fn the_options_choose_the_rules_of_type_leak() {
    // (item, what the 8 option strings give: (allow_primitive, allow_std_prelude, repeater))
    type Row = (&'static str, fn(Opts) -> Want);
    let rows: Vec<Row> = vec![
        // `allow_primitive`: a primitive needs no repeater, and with one it is not checked.
        ("pub struct S { pub a: u8 }", |o| {
            match (o.repeater, o.primitive) {
                (false, true) => checked(),
                (false, false) => cannot_name("u8"),
                (true, true) => Want::Accepted(table(0, 0)),
                (true, false) => Want::Accepted(Acc {
                    meta: Some((1, 0)),
                    entries: Some(&["u8"]),
                    impls: 1,
                    ..Acc::default()
                }),
            }
        }),
        // `allow_std_prelude`: a type of the prelude.
        ("pub struct S { pub a: String }", |o| {
            match (o.repeater, o.prelude) {
                (false, false) => cannot_name("String"),
                (false, true) => bare(),
                (true, false) => Want::Accepted(Acc {
                    meta: Some((1, 0)),
                    entries: Some(&["String"]),
                    impls: 1,
                    ..Acc::default()
                }),
                (true, true) => Want::Accepted(Acc {
                    meta: Some((0, 0)),
                    ..Acc::default()
                }),
            }
        }),
        // `allow_std_prelude`: a trait of the prelude. One error of type-leak's passes through:
        // at the definition without a repeater, in the META with one.
        ("pub struct S<T: Clone>(pub T);", |o| {
            match (o.repeater, o.prelude) {
                (false, false) => Want::Foreign("Clone"),
                (false, true) => bare(),
                (true, false) => Want::Accepted(Acc {
                    meta: Some((0, 1)),
                    marker: true,
                    ..Acc::default()
                }),
                (true, true) => Want::Accepted(Acc {
                    meta: Some((0, 0)),
                    ..Acc::default()
                }),
            }
        }),
        // `crate_paths()` and `external_crates()` are always in the rules.
        ("pub struct S { pub a: ::other::X<crate::Y> }", |o| {
            Want::Accepted(Acc {
                meta: if o.repeater { Some((0, 0)) } else { None },
                ..Acc::default()
            })
        }),
        // A relative type needs a repeater, whatever the options.
        ("pub struct S { pub a: Local }", |o| {
            if o.repeater {
                Want::Accepted(Acc {
                    meta: Some((1, 0)),
                    entries: Some(&["Local"]),
                    impls: 1,
                    ..Acc::default()
                })
            } else {
                cannot_name("Local")
            }
        }),
    ];
    for (item, want) in &rows {
        for o in all_options() {
            expect(item, o, &want(o));
        }
    }
}

// ---- the invariants of the smoke tests ---------------------------------

/// What the smoke tests know of the item that they run.
struct Case {
    opts: Opts,
    alias: bool,
    module: bool,
    /// An item that `try_announce` refuses for its kind (a `fn`).
    refusable: bool,
}

#[derive(Debug, Default)]
struct Stats {
    runs: usize,
    accepted: usize,
    rejected: usize,
    refused: usize,
    metas: usize,
    metas_with_errors: usize,
    check_items: usize,
    violations: Vec<String>,
}

impl Stats {
    fn assert_clean(&self, what: &str) {
        assert!(
            self.violations.is_empty(),
            "{}: {} violations in {} runs, the first ones:\n{}",
            what,
            self.violations.len(),
            self.runs,
            self.violations
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

/// I2 to I8 on one answer. Pushes what does not hold onto `bad`.
fn check(cx: &Case, a: &Answer, st: &mut Stats, bad: &mut Vec<String>) {
    st.runs += 1;
    let rep = cx.opts.repeater;
    // I2: only a kind that `try_announce` refuses is refused.
    if let Some(e) = &a.refused {
        st.refused += 1;
        if !cx.refusable || !e.contains("supports struct, enum") {
            bad.push(format!("refused: {}", e));
        }
        return;
    }
    if cx.refusable {
        bad.push("not refused".into());
    }
    if !a.errors.is_empty() {
        st.rejected += 1;
        check_rejected(cx, a, bad);
        return;
    }
    st.accepted += 1;
    // I5: an accepted item.
    if !a.trampoline {
        bad.push("no trampoline".into());
    }
    if a.check_items > 1 {
        bad.push(format!("{} check items", a.check_items));
    }
    if !a.bad_check.is_empty() {
        bad.push(format!("malformed check: {:?}", a.bad_check));
    }
    if let Some(names) = &a.checked {
        st.check_items += 1;
        let distinct: BTreeSet<&String> = names.iter().collect();
        if distinct.len() != names.len() {
            bad.push(format!("a name twice in the check: {:?}", names));
        }
        if names.is_empty() {
            bad.push("an empty check".into());
        }
        if cx.module {
            bad.push("a module has a check".into());
        }
    }
    // I6: the META.
    if rep && !cx.module && !cx.alias {
        match &a.meta {
            Some(Ok(t)) => {
                st.metas += 1;
                check_meta(a, t, st, bad);
            }
            Some(Err(e)) => bad.push(format!("the META does not read: {}", e)),
            None => bad.push("no META with a repeater".into()),
        }
    } else if a.meta.is_some() || a.repeater_impls != 0 || a.marker {
        bad.push(format!("impls, marker or META without a repeater: {:?}", a));
    }
}

/// I4: a rejected item.
fn check_rejected(cx: &Case, a: &Answer, bad: &mut Vec<String>) {
    let rep = cx.opts.repeater;
    if a.trampoline || a.check_items > 0 || a.repeater_impls > 0 || a.marker {
        bad.push(format!("rejected, and yet it emits: {:?}", a));
    }
    // announce's errors come first, then type-leak's errors, and announce has one for each type.
    let own: Vec<bool> = a.errors.iter().map(|m| is_own(m)).collect();
    if own.windows(2).any(|w| !w[0] && w[1]) {
        bad.push(format!(
            "an error of announce's after an error: {:?}",
            a.errors
        ));
    }
    let mut seen = BTreeSet::new();
    for (m, own) in a.errors.iter().zip(&own) {
        if m.trim().is_empty() {
            bad.push("an empty message".into());
        }
        if !*own {
            continue;
        }
        // The text of the type, whatever the kind of the item.
        match own_type(m, true).or_else(|| own_type(m, false)) {
            None => bad.push(format!("an error that names no type: {}", m)),
            Some(ty) if !seen.insert(ty) => bad.push(format!(
                "two errors of announce's for `{}`: {:?}",
                ty, a.errors
            )),
            Some(_) => {}
        }
        if rep {
            bad.push(format!("asks for the repeater that is there: {}", m));
        }
        if cx.alias && own_type(m, true).is_none() {
            bad.push(format!("an alias is told to add a repeater: {}", m));
        }
        if !cx.alias && own_type(m, false).is_none() {
            bad.push(format!("a type alias text on another kind: {}", m));
        }
    }
    if rep && !cx.alias && !cx.module {
        // The errors of type-leak go to the META, and its entries all get an impl: nothing is
        // left to report at the definition.
        bad.push(format!("an error with a repeater: {:?}", a.errors));
    }
    if rep && (cx.alias || cx.module) {
        let want = if cx.alias {
            "`repeater` is not supported on type aliases; write the right-hand side with absolute paths"
        } else {
            "`repeater` is supported on struct, enum, union and trait items"
        };
        if a.errors != [want] {
            bad.push(format!("a repeater where none is taken: {:?}", a.errors));
        }
    }
}

/// I6 (the META with a repeater), I7 (the consumer) and I8 (`same_context_check`).
fn check_meta(a: &Answer, t: &TypeLeak, st: &mut Stats, bad: &mut Vec<String>) {
    let n = entries(t).len();
    let errors = t.referrer.errors().len();
    if errors > 0 {
        st.metas_with_errors += 1;
    }
    // The errors that a copy as written writes, which `item_resolved` and `resolve` report.
    let written = (t.referrer.errors().iter())
        .filter(|e| !only_where_a_type_is_written_for_self(e))
        .count();
    if tidy(&t.projection.path) != "crate::__repeater" {
        bad.push(format!("the projection is {}", tidy(&t.projection.path)));
    }
    if a.repeater_impls != n {
        bad.push(format!(
            "{} entries, {} impls: {:?}",
            n, a.repeater_impls, a.impl_texts
        ));
    }
    if a.marker != (errors > 0) {
        bad.push(format!("marker {} with {} errors", a.marker, errors));
    }
    if a.marker && a.marker_id != Some(t.projection.id) {
        bad.push(format!(
            "the marker is for {:?}, the META has id {}",
            a.marker_id, t.projection.id
        ));
    }
    match syn::parse2::<TypeLeak>(t.meta()) {
        Ok(back) if back.meta().to_string() == t.meta().to_string() => {}
        Ok(_) => bad.push("the META does not round-trip".into()),
        Err(e) => bad.push(format!("the META does not read back: {}", e)),
    }
    let entry = a.entry.clone().unwrap();
    // I7: what a callback does with the table.
    match input_of(&entry).entries[0].item_resolved() {
        Ok(_) if written == 0 => {}
        Err(e) if written > 0 => {
            let got = e.into_iter().count();
            if got != written {
                bad.push(format!(
                    "item_resolved reports {} of {} errors",
                    got, written
                ));
            }
        }
        Ok(_) => bad.push(format!("item_resolved is Ok with {} errors", written)),
        Err(e) => bad.push(format!("item_resolved fails with no errors: {}", e)),
    }
    // I8: a callback that visits the item with `resolve` and checks the module for the errors. The
    // item is rewritten with the errors in it, and the check has an item for each distinct error.
    let input = input_of(&entry);
    let entry = &input.entries[0];
    let table = entry.type_leak().unwrap().unwrap();
    let mut item = entry.item().unwrap();
    match table.resolve(&mut item) {
        Ok(()) if written == 0 => match entry.same_context_check(&[]) {
            Ok(check) if check.is_empty() => {}
            other => bad.push(format!(
                "a check of no errors: {:?}",
                other.map(|c| c.to_string())
            )),
        },
        Err(found) if written > 0 => {
            if found.len() != written {
                bad.push(format!(
                    "resolve reports {} of {} errors",
                    found.len(),
                    written
                ));
            }
            match entry.same_context_check(&found) {
                Ok(check) => {
                    let text: String = check.to_string().split_whitespace().collect();
                    let items = syn::parse2::<syn::File>(check).map(|f| f.items.len());
                    match items {
                        Ok(n) if n >= 1 && n <= written => {
                            // The check names the probe of the marker through the repeater only.
                            let call = format!(
                                "announce_repeater::__AnnounceProbe::<{}u64>.__announce_ctx()",
                                t.projection.id
                            );
                            if !text.contains(&call)
                                || !text.contains("crate::__repeater::__AnnounceProbe<R>")
                                || !text.contains("usecrate::__repeaterasannounce_repeater;")
                                || text.contains("announce::")
                            {
                                bad.push(format!("the check does not name the repeater: {}", text));
                            }
                        }
                        other => {
                            bad.push(format!("{:?} items of check for {} errors", other, written))
                        }
                    }
                }
                Err(e) => bad.push(format!("same_context_check fails: {}", e)),
            }
        }
        Ok(()) => bad.push(format!("resolve is Ok with {} errors", written)),
        Err(e) => bad.push(format!("resolve fails with no errors: {}", e)),
    }
}

/// An error of a `Self` that compiles as written, and breaks only where a copy writes a type for
/// `Self` that adds a lifetime to the inputs of a signature (type-leak's `written_by_host`): a
/// copy as written does not write it.
fn only_where_a_type_is_written_for_self(e: &type_leak::ErrorItem) -> bool {
    e.syntax.to_string() == "Self"
        && e.reason != type_leak::Reason::BoundCycle
        && (e.assumptions.iter()).all(|a| matches!(a, type_leak::Assumption::NoLifetimes(_)))
}

/// The item without the attributes that send it through the runner.
fn stripped(item: &Item) -> Item {
    let mut item = item.clone();
    strip_outer_attrs(&mut item);
    item
}

/// Runs an item under every combination, and checks I1 to I9.
fn run_item(item: &Item, combos: &[Opts], st: &mut Stats) {
    let item = stripped(item);
    let src = item.to_token_stream().to_string();
    let mut accepted = BTreeMap::new();
    for &o in combos {
        let cx = Case {
            opts: o,
            alias: matches!(item, Item::Type(_)),
            module: matches!(item, Item::Mod(_)),
            refusable: matches!(item, Item::Fn(_)),
        };
        // I1: no panic. (No panic hook: it is global to the test binary.)
        let text = o.text();
        let a = catch_unwind(AssertUnwindSafe(|| analyse(&text, item.to_token_stream())))
            .unwrap_or_else(|_| panic!("analyse panics on {} [{}]", src, text));
        let mut bad = Vec::new();
        check(&cx, &a, st, &mut bad);
        st.violations.extend(
            bad.into_iter()
                .map(|w| format!("{} [{}]: {}", src, text, w)),
        );
        accepted.insert(o, a.refused.is_none() && a.errors.is_empty());
    }
    // I9: more allowed names never turn an accepted item into a rejected one. Not asserted
    // with a repeater: there an entry that has no impl is rejected at the definition, but once
    // another bound of the item has an entry, type-leak makes the same part one of its errors,
    // which the META carries, and the item is accepted. Turning an option off can make that
    // happen.
    for (&p, &pa) in &accepted {
        for (&q, &qa) in &accepted {
            if !p.repeater
                && !q.repeater
                && p.primitive <= q.primitive
                && p.prelude <= q.prelude
                && pa
                && !qa
            {
                st.violations.push(format!(
                    "{}: accepted under [{}], rejected under [{}]",
                    src,
                    p.text(),
                    q.text()
                ));
            }
        }
    }
}

/// The options of the smoke tests: the 8 combinations with the knob, `some` otherwise.
fn options_of(some: &[Opts]) -> Vec<Opts> {
    if std::env::var_os("ANNOUNCE_ANALYSIS_ALL_OPTIONS").is_some() {
        all_options()
    } else {
        some.to_vec()
    }
}

fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

// ---- T3: the items of the repository -----------------------------------

/// The struct, enum, union, trait and type items of `file`, at any depth of inline modules.
fn items_of(file: &syn::File) -> Vec<Item> {
    fn walk(items: &[Item], out: &mut Vec<Item>) {
        for i in items {
            match i {
                Item::Struct(_)
                | Item::Enum(_)
                | Item::Union(_)
                | Item::Trait(_)
                | Item::Type(_) => out.push(i.clone()),
                Item::Mod(m) => {
                    if let Some((_, inner)) = &m.content {
                        walk(inner, out);
                    }
                }
                Item::Fn(f) => {
                    // Items declared in a function body (the UI tests do that).
                    for s in &f.block.stmts {
                        if let syn::Stmt::Item(it) = s {
                            walk(std::slice::from_ref(it), out);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&file.items, &mut out);
    out
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    // Symlinks are skipped: `tests/tests` points back to `tests`.
    let mut paths: Vec<(PathBuf, std::fs::FileType)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.path(), e.file_type().ok()?)))
        .filter(|(_, t)| !t.is_symlink())
        .collect();
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    for (p, t) in paths {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if t.is_dir() {
            if name != "target" {
                rust_files(&p, out);
            }
        } else if p.extension().map_or(false, |e| e == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn smoke_on_the_items_of_the_repository() {
    let t = Instant::now();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    if !root.join("core").join("Cargo.toml").exists() {
        // The package unpacked alone, without the repository around it.
        return;
    }
    let mut files = Vec::new();
    for dir in ["tests", "core/src/check", "core/src/format", "src"] {
        rust_files(&root.join(dir), &mut files);
    }
    let (mut parsed, mut seen, mut items) = (0, BTreeSet::new(), Vec::new());
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        if let Ok(file) = syn::parse_file(&text) {
            parsed += 1;
            for it in items_of(&file) {
                if seen.insert(stripped(&it).to_token_stream().to_string()) {
                    items.push(it);
                }
            }
        }
    }
    let combos = options_of(&[
        Opts::new(true, false, false),
        Opts::new(true, true, false),
        Opts::new(false, false, true),
    ]);
    let mut st = Stats::default();
    for it in &items {
        run_item(it, &combos, &mut st);
    }
    println!(
        "repository: {} files, {} items, {:?}, {:?}",
        parsed,
        items.len(),
        st,
        t.elapsed()
    );
    st.assert_clean("the items of the repository");
    assert!(parsed > 20, "only {} files parsed", parsed);
    assert!(items.len() > 200, "only {} distinct items", items.len());
    assert!(st.accepted * 10 > st.runs, "{:?}", st);
    assert!(st.rejected * 10 > st.runs, "{:?}", st);
    assert!(st.metas_with_errors > 0, "no META with errors: {:?}", st);
    assert!(st.check_items > 0, "no check: {:?}", st);
}

// ---- T4: random items --------------------------------------------------

/// xorshift64*: the same items on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

/// What a type may name where it is written.
#[derive(Clone)]
struct Ctx {
    types: Vec<&'static str>,
    consts: Vec<&'static str>,
    /// A trait item (`Self::Out` and the like make sense).
    in_trait: bool,
    /// `'a` is declared.
    lifetime: bool,
    /// Only forms that resolve everywhere, mostly: the share of "good" leaves.
    good: usize,
}

const PRIMS: &[&str] = &[
    "u8", "u32", "bool", "char", "str", "f32", "f64", "usize", "i8", "i128",
];
const GOOD_PATHS: &[&str] = &[
    "::std::string::String",
    "::core::marker::PhantomData<u8>",
    "crate::Local",
    "crate::m::Item",
    "::core::option::Option<u8>",
];
const BAD_LEAVES: &[&str] = &[
    "Local",
    "inner::Item",
    "super::X",
    "std::vec::Vec<u8>",
    "Self::A::B",
    "::other::Wrap<u8>",
    "_",
    "m!()",
    "dyn ::core::fmt::Debug",
    "dyn Local",
    "impl ::core::fmt::Debug",
    "impl Local",
    "<u8 as ::core::ops::Add>::Output",
    "for<'a> fn(&'a u8) -> &'a u8",
    "Local<'_>",
    "&'_ u8",
    "[u8; LOCAL_N]",
    "[u8; ::core::mem::size_of::<u8>()]",
    "(Local, u8)",
    "fn(Local) -> u8",
    "[Local; 2]",
    "$crate::Local",
];
const PRELUDE_LEAVES: &[&str] = &[
    "Vec<u8>",
    "Option<u8>",
    "String",
    "Box<u8>",
    "Result<u8, u8>",
];

fn gen_type(r: &mut Rng, c: &Ctx, depth: usize) -> String {
    if depth == 0 || r.chance(35) {
        if r.chance(c.good) {
            let mut leaves: Vec<String> = PRIMS.iter().map(|s| s.to_string()).collect();
            leaves.extend(GOOD_PATHS.iter().map(|s| s.to_string()));
            leaves.push("Self".into());
            for t in &c.types {
                leaves.push(t.to_string());
                leaves.push(format!("{}::Output", t));
            }
            if c.in_trait {
                leaves.push("Self::Out".into());
            }
            return leaves[r.below(leaves.len())].clone();
        }
        return match r.below(10) {
            0..=3 => r.pick(BAD_LEAVES).to_string(),
            4..=6 => r.pick(PRELUDE_LEAVES).to_string(),
            7 => "Self::Out".into(),
            8 => "Self".into(),
            _ => format!("{}::Out", c.types.first().copied().unwrap_or("Local")),
        };
    }
    let inner = |r: &mut Rng| gen_type(r, c, depth - 1);
    match r.below(16) {
        0 => format!("&{}", inner(r)),
        1 if c.lifetime => format!("&'a {}", inner(r)),
        1 => format!("&'b {}", inner(r)),
        2 => format!("&'static {}", inner(r)),
        3 => format!("&mut {}", inner(r)),
        4 => format!("*const {}", inner(r)),
        5 => format!("[{}]", inner(r)),
        6 => {
            let len = if c.consts.is_empty() || r.chance(40) {
                r.pick(&[
                    "3",
                    "crate::N",
                    "Self::N",
                    "LOCAL_N",
                    "2 * 3",
                    "::core::mem::size_of::<u8>()",
                ])
                .to_string()
            } else {
                c.consts[r.below(c.consts.len())].to_string()
            };
            format!("[{}; {}]", inner(r), len)
        }
        7 => format!("({}, {})", inner(r), inner(r)),
        8 => format!("({},)", inner(r)),
        9 => format!("fn({}) -> {}", inner(r), inner(r)),
        10 => format!("::std::vec::Vec<{}>", inner(r)),
        11 => format!("::core::option::Option<{}>", inner(r)),
        12 => format!("::std::boxed::Box<{}>", inner(r)),
        13 => format!("crate::Wrap<{}, {}>", inner(r), inner(r)),
        14 => format!("Local<{}>", inner(r)),
        _ => format!("Vec<{}>", inner(r)),
    }
}

const BOUNDS: &[&str] = &[
    "::core::convert::From<Self>",
    "::core::convert::Into<Self::Out>",
    "::core::iter::Iterator<Item = Self::Out>",
    "::core::ops::Fn(&Self) -> u8",
    "::core::ops::Fn(&u8) -> &u8",
    "::core::ops::FnMut(&mut u8, &u8) -> u8",
    "::core::convert::AsRef<[u8]>",
    "::core::ops::Add<u8, Output = u8>",
    "::core::borrow::Borrow<T>",
    "::core::borrow::Borrow<T::Output>",
    "::core::convert::From<[u8; N]>",
    "::core::convert::From<[u8; Self::N]>",
    "::core::fmt::Debug",
    "::core::clone::Clone + ::core::marker::Copy",
    "crate::Tr",
    "::core::ops::Add<Output = u8>",
    "::core::ops::Fn(u8) -> u8",
    "::core::iter::Iterator<Item = u8>",
    "::core::convert::From<u8>",
    "Sized",
    "?Sized",
    "'a",
];
const BAD_BOUNDS: &[&str] = &[
    "Clone",
    "Local",
    "std::fmt::Debug",
    "Iterator<Item = Local>",
    "Fn(Local)",
    "for<'b> ::core::ops::Fn(&'b u8)",
    "::other::Tr",
];

fn gen_bound(r: &mut Rng, good: usize) -> String {
    if r.chance(good) {
        r.pick(BOUNDS).to_string()
    } else {
        r.pick(BAD_BOUNDS).to_string()
    }
}

/// `<..>` and its names: type parameters and const parameters.
fn gen_generics(r: &mut Rng, c: &mut Ctx, allow_lifetime: bool) -> String {
    let mut params = Vec::new();
    if allow_lifetime && r.chance(30) {
        params.push("'a".to_string());
        c.lifetime = true;
    }
    if r.chance(45) {
        let name = r.pick(&["T", "U"]);
        let g = c.good;
        let p = match r.below(5) {
            0 => name.to_string(),
            1 => format!("{}: {}", name, gen_bound(r, g)),
            2 => format!("{}: {} + {}", name, gen_bound(r, g), gen_bound(r, g)),
            3 => format!(
                "{} = {}",
                name,
                r.pick(&[
                    "u8",
                    "Local",
                    "crate::Local",
                    "Self",
                    "Self::Out",
                    "&'a u8",
                    "&'static u8",
                    "::std::vec::Vec<Self>",
                    "T",
                    "[u8; 2]"
                ])
            ),
            _ => format!("{}: ?Sized", name),
        };
        c.types.push(if name == "T" { "T" } else { "U" });
        params.push(p);
    }
    if r.chance(25) {
        // `f32` and `str` are no type of a const generic.
        // `::core::primitive::u8` is no name that can be shadowed.
        let ty = r.pick(&[
            "usize",
            "u8",
            "bool",
            "char",
            "i16",
            "f32",
            "str",
            "::core::primitive::u8",
            "Idx",
            "crate::Idx",
        ]);
        let default = if r.chance(30) { " = 3" } else { "" };
        params.push(format!("const N: {}{}", ty, default));
        c.consts.push("N");
    }
    if params.is_empty() {
        String::new()
    } else {
        format!("<{}>", params.join(", "))
    }
}

fn gen_where(r: &mut Rng, c: &Ctx) -> String {
    if !r.chance(30) {
        return String::new();
    }
    let mut preds = Vec::new();
    for _ in 0..1 + r.below(2) {
        let bounded = match r.below(9) {
            0 | 1 if !c.types.is_empty() => c.types[r.below(c.types.len())].to_string(),
            2 => "Self".to_string(),
            3 => "Self::Out".to_string(),
            4 if !c.types.is_empty() => format!("{}::Output", c.types[0]),
            5 => "&'a T".to_string(),
            6 => "(T, u8)".to_string(),
            _ => gen_type(r, c, 1),
        };
        preds.push(format!("{}: {}", bounded, gen_bound(r, c.good)));
    }
    format!(" where {}", preds.join(", "))
}

fn gen_fields(r: &mut Rng, c: &Ctx, named: bool) -> String {
    let n = r.below(4);
    let fields: Vec<String> = (0..n)
        .map(|i| {
            let ty = gen_type(r, c, 2);
            if named {
                format!("pub f{}: {}", i, ty)
            } else {
                ty
            }
        })
        .collect();
    fields.join(", ")
}

fn gen_method(r: &mut Rng, c: &Ctx, i: usize) -> String {
    let mut c = c.clone();
    let g = gen_generics(r, &mut c, true);
    let g = g.replace("const N", "const M").replace("= 3", "");
    if g.contains("const M") {
        c.consts.push("M");
    }
    let recv = if c.lifetime {
        r.pick(&[
            "&self",
            "&mut self",
            "self",
            "&'a self",
            "&'a mut self",
            "self: ::std::boxed::Box<Self>",
            "self: Box<Self>",
            "self: &Self",
            "self: &'a Self",
            "self: ::std::rc::Rc<Self>",
            "self: ::core::pin::Pin<&mut Self>",
            "",
        ])
    } else {
        r.pick(&[
            "&self",
            "&mut self",
            "self",
            "&'b self",
            "self: ::std::boxed::Box<Self>",
            "self: &mut Self",
            "",
        ])
    };
    let mut args = vec![recv.to_string()];
    for k in 0..r.below(3) {
        args.push(format!("a{}: {}", k, gen_type(r, &c, 2)));
    }
    let args: Vec<String> = args.into_iter().filter(|a| !a.is_empty()).collect();
    let ret = if r.chance(70) {
        format!(" -> {}", gen_type(r, &c, 2))
    } else {
        String::new()
    };
    let wh = gen_where(r, &c);
    let body = if r.chance(15) { " { helper() }" } else { ";" };
    format!("fn m{}{}({}){}{}{}", i, g, args.join(", "), ret, wh, body)
}

fn gen_item(r: &mut Rng) -> String {
    let good = if r.chance(50) { 95 } else { 70 };
    let mut c = Ctx {
        types: Vec::new(),
        consts: Vec::new(),
        in_trait: false,
        lifetime: false,
        good,
    };
    let kind = r.below(10);
    let attrs = r.pick(&[
        "",
        "",
        "#[derive(Clone)] ",
        "#[doc = \"x\"] ",
        "#[cfg(a)] #[repr(C)] ",
    ]);
    let generics = gen_generics(r, &mut c, true);
    match kind {
        0..=2 => {
            let named = r.chance(70);
            if r.chance(10) {
                format!("{}struct S{}{};", attrs, generics, gen_where(r, &c))
            } else if named {
                format!(
                    "{}struct S{}{} {{ {} }}",
                    attrs,
                    generics,
                    gen_where(r, &c),
                    gen_fields(r, &c, true)
                )
            } else {
                format!(
                    "{}struct S{}({}){};",
                    attrs,
                    generics,
                    gen_fields(r, &c, false),
                    gen_where(r, &c)
                )
            }
        }
        3..=4 => {
            let n = 1 + r.below(3);
            let variants: Vec<String> = (0..n)
                .map(|i| match r.below(4) {
                    0 => format!("V{}", i),
                    1 => format!("V{}({})", i, gen_fields(r, &c, false)),
                    2 => format!("V{} {{ {} }}", i, gen_fields(r, &c, true)),
                    _ => format!(
                        "V{} = {}",
                        i,
                        r.pick(&[
                            "1",
                            "crate::N",
                            "LOCAL",
                            "-2",
                            "1 << 2",
                            "Self::N",
                            "N",
                            "::core::primitive::u8::MAX"
                        ])
                    ),
                })
                .collect();
            format!(
                "{}enum E{}{} {{ {} }}",
                attrs,
                generics,
                gen_where(r, &c),
                variants.join(", ")
            )
        }
        5 => format!(
            "{}union U{} {{ {} }}",
            attrs,
            generics,
            gen_fields(r, &c, true)
        ),
        6 => {
            let ctype = gen_type(r, &c, 3);
            format!("{}type A{} = {};", attrs, generics, ctype)
        }
        _ => {
            c.in_trait = true;
            let supers = if r.chance(30) {
                let mut b = gen_bound(r, c.good);
                if r.chance(30) {
                    b = format!("{} + {}", b, gen_bound(r, c.good));
                }
                format!(": {}", b)
            } else {
                String::new()
            };
            let mut items = Vec::new();
            for i in 0..r.below(5) {
                match r.below(8) {
                    0 => items.push(format!(
                        "type Out{};",
                        if r.chance(50) {
                            format!(": {}", gen_bound(r, c.good))
                        } else {
                            String::new()
                        }
                    )),
                    1 => items.push("type Out = u8;".to_string()),
                    2 => items.push(format!(
                        "type G<'a>: {} where Self: 'a;",
                        gen_bound(r, c.good)
                    )),
                    3 => items.push(format!("const C{}: {};", i, gen_type(r, &c, 1))),
                    4 => items.push(format!(
                        "const D{}: usize = {};",
                        i,
                        r.pick(&["3", "crate::N", "LOCAL", "Self::N", "2 + 1"])
                    )),
                    _ => items.push(gen_method(r, &c, i)),
                }
            }
            // `Out` is declared once.
            let mut seen_out = false;
            items.retain(|i| {
                if i.starts_with("type Out") {
                    let keep = !seen_out;
                    seen_out = true;
                    keep
                } else {
                    true
                }
            });
            format!(
                "{}trait Tr{}{}{} {{ {} }}",
                attrs,
                generics,
                supers,
                gen_where(r, &c),
                items.join(" ")
            )
        }
    }
}

#[test]
fn smoke_on_random_items() {
    let t = Instant::now();
    let count = env_number("ANNOUNCE_ANALYSIS_ITEMS", 200) as usize;
    let mut r = Rng(0x9E37_79B9_7F4A_7C15 ^ env_number("ANNOUNCE_ANALYSIS_SEED", 0));
    let all = std::env::var_os("ANNOUNCE_ANALYSIS_ALL_OPTIONS").is_some();
    let (mut parsed, mut st) = (0, Stats::default());
    for _ in 0..count {
        let it = match syn::parse_str::<Item>(&gen_item(&mut r)) {
            Ok(it) => it,
            Err(_) => continue,
        };
        parsed += 1;
        // An item in two is announced with a repeater, the others without.
        let combos = if all {
            all_options()
        } else {
            four(parsed % 2 == 1)
        };
        run_item(&it, &combos, &mut st);
    }
    println!(
        "random: {} of {} items, {:?}, {:?}",
        parsed,
        count,
        st,
        t.elapsed()
    );
    st.assert_clean("random items");
    assert!(
        parsed * 10 > count * 8,
        "only {} of {} items parsed",
        parsed,
        count
    );
    // The test has something to say: a fair share of the runs is accepted, and a fair share is not.
    assert!(st.accepted * 8 > st.runs, "{:?}", st);
    assert!(st.accepted * 8 < st.runs * 7, "{:?}", st);
    assert!(st.metas_with_errors > 0, "no META with errors: {:?}", st);
}

// ---- T5: the shapes -----------------------------------------------------

/// Shapes that the generator never makes: `async fn`, variadics, patterns as arguments, a macro
/// in a trait, GATs with const parameters, raw names, items named like primitives. There is
/// no expected verdict: the invariants of the smoke tests have to hold for each of them.
const SHAPES: &[&str] = &[
    // The benchmark's items.
    "pub trait D { fn m0(&self, x: u32) -> u32; fn m1(&self, x: u32) -> u32; }",
    "pub struct D { pub f0: u32, pub f1: u32 }",
    "struct S;",
    "struct S(u8, bool, str);",
    "pub enum E { A, B(u8), C { x: u8, y: (u8, bool) }, D = 4 }",
    "pub union U { a: u8, b: [u8; 4] }",
    "type A = (u8, [u8; 3], &'static str, fn(u8) -> bool);",
    "type B<T> = ::std::vec::Vec<T>;",
    // Absolute paths, generics, lifetimes, const generics and bounds.
    "struct S { a: ::std::vec::Vec<u8>, b: ::core::option::Option<crate::Local>, c: crate::m::T<u8> }",
    "struct S<T> { a: T, b: ::std::boxed::Box<T>, c: T::Output }",
    "struct S { a: *const u8, b: *mut u8, c: &'static u8, d: &'static mut u8, e: [u8] }",
    "trait Tr { type Out; fn f(&self) -> Self::Out; fn g(&self, o: &Self) -> bool; fn h(self) -> Self; }",
    "trait Tr { type Out; fn f(&self) -> (Self::Out, Self); fn g(&mut self) -> &Self::Out; }",
    "trait Tr { type Out; fn f(&self) -> ::std::boxed::Box<Self::Out>; fn g(&self) -> [Self::Out; 2]; }",
    "trait Tr<T> { fn f(&self, t: T) -> T; fn g<U>(&self, u: U) -> (T, U); }",
    "trait Tr<'a> { fn f(&'a self) -> &'a u8; fn g<'b>(&self, x: &'b u8) -> &'b u8; }",
    "trait Tr: ::core::fmt::Debug + ::core::marker::Sized + 'static { fn f(&self) where Self: ::core::marker::Sized; }",
    "struct S<T: ?Sized>(::std::boxed::Box<T>);",
    "trait Tr { fn f<U: ?Sized>(&self, u: &U); }",
    "trait Tr { type G<'a>: ::core::fmt::Debug where Self: 'a; const C: usize; const D: u8 = 3; }",
    "trait Tr { fn f(&self) -> u8 { helper() } }",
    "struct S<const N: usize> { a: [u8; N], b: [u8; 2 * N + 1] }",
    "struct S<T: ?Sized + ::core::fmt::Debug, const N: usize = 3> where T: ::core::clone::Clone { a: [u8; N], b: &'static T }",
    "struct S<'a, T: 'a> { a: &'a T, b: &'a [T] }",
    "trait Tr { fn f<const N: usize>(&self) -> [u8; N]; }",
    "struct S { a: [u8; crate::N], b: [u8; ::core::primitive::usize::MAX] }",
    "enum E { A = crate::N, B = 3, C = 1 << 3 }",
    "trait Tr { fn f(&self, g: fn(u8, bool) -> ::std::vec::Vec<u8>); }",
    "trait Tr { fn f<F: ::core::ops::Fn(u8) -> u8>(&self, f: F) -> u8; }",
    "trait Tr { fn f<T>(&self, t: T) where T: ::core::iter::Iterator<Item = u8>; }",
    "struct S { a: (), b: ! }",
    "trait Tr { fn f(&self, _: u8, mut x: u16) -> u32; }",
    "mod m { pub struct S(Local); }",
    "struct S { a: Vec<u8>, b: Option<Box<Self>>, c: String }",
    "trait Tr: Clone + Send + Sync { fn f(&self) -> Option<u8>; }",
    "struct S<T: Clone + Default> where T: PartialEq { a: Vec<T>, b: Result<T, String> }",
    "trait Tr { fn f<I: IntoIterator<Item = u8>>(&self, i: I) -> Box<Self>; }",
    // `Sized`, and `?Sized`.
    "trait Tr: Sized { fn f(&self) where Self: Sized; }",
    "struct S<T: Sized + ?Sized>(::std::boxed::Box<T>);",
    // Relative paths, prelude names and bounds.
    "struct S { a: Local }",
    "struct S { a: inner::Item }",
    "struct S { a: super::X }",
    "struct S { a: std::vec::Vec<u8> }",
    "struct S { a: Vec<u8> }",
    "struct S { a: Option<u8> }",
    "struct S { a: ::std::vec::Vec<Local> }",
    "struct S<T> { a: Vec<T> }",
    "struct S<T> { a: Local<T> }",
    "struct S { a: [u8; N] }",
    "struct S { a: [u8; LOCAL] }",
    "struct S { a: [u8; ::core::mem::size_of::<u8>()] }",
    "enum E { A = LOCAL }",
    "enum E { A = f() }",
    "trait Tr: Base { }",
    "trait Tr { fn f<T: Display>(&self, t: T); }",
    "struct S<T: Clone>(T);",
    "struct S<T: Sized>(T);",
    "trait Tr: Sized {}",
    "trait Tr { fn f(&self) where Self: Sized; }",
    // `TryFrom`, `TryInto` and `FromIterator`.
    "struct S<T: TryFrom<u8>>(T);",
    "trait Tr { fn f<I: FromIterator<u8>>(&self) -> I; }",
    "struct S<T> where T: Debug { a: T }",
    "trait Tr { fn f(&self) where Self: Clone; }",
    "trait Tr { fn f(&self, x: Local); }",
    // `Self` forms.
    "struct S { a: Self::A }",
    "struct S<T> { a: T::A::B }",
    "type A = Self;",
    "type A<T> = T::Out::X;",
    "trait Tr { type Out; fn f(&self) -> Self::Out::X; }",
    "trait Tr { fn f(&self) -> Local<Self>; }",
    "trait Tr { type Out; fn f(&self) -> Local<Self::Out>; }",
    "trait Tr { type G<'a>; fn f<'a>(&'a self) -> Self::G<'a>; }",
    "trait Tr { fn f(&self) where Self::Out: Clone; }",
    // Forms with a syntax of their own: `dyn`, `impl`, qualified paths, macros, `for<..>`,
    // patterns, `async`, variadics.
    "struct S { a: Box<dyn ::core::fmt::Debug> }",
    "struct S { a: &'static dyn ::core::fmt::Debug }",
    "trait Tr { fn f(&self) -> impl ::core::fmt::Debug; }",
    "trait Tr { fn f(&self, x: impl ::core::fmt::Debug); }",
    "struct S { a: <u8 as ::core::ops::Add>::Output }",
    "trait Tr { fn f<T: ::core::ops::Add>(&self) -> <T as ::core::ops::Add>::Output; }",
    "struct S { a: ::other::Wrap<u8> }",
    "struct S { a: _ }",
    "struct S { a: m!() }",
    "struct S<'a> { a: &'_ u8, b: &'a u8 }",
    "struct S { a: for<'a> fn(&'a u8) -> &'a u8 }",
    "struct S<F: for<'a> ::core::ops::Fn(&'a u8)>(F);",
    "struct S<T> where for<'a> &'a T: ::core::marker::Copy { a: T }",
    "struct S<T> where Vec<T>: ::core::clone::Clone { a: T }",
    "struct S<const N: Idx>;",
    "struct S<T, const N: usize> { a: Foo<N> }",
    "trait Tr { fn f(&self, (a, b): (u8, u8)); }",
    "trait Tr { async fn f(&self) -> u8; }",
    "trait Tr { unsafe extern \"C\" fn f(&self, ...); }",
    "trait Tr { m!(); }",
    "trait Tr { const N: usize = size_of::<u8>(); }",
    "trait Tr { const N: ::core::option::Option<u8> = None; }",
    "trait Tr { type Out: Local; }",
    "pub(in crate::m) struct S;",
    "fn f() {}",
    "struct S { a: u8 }",
    "struct S { a: u8, b: u8, c: ::std::vec::Vec<u8>, d: [u16; 3] }",
    "struct S(*const bool, &'static str, (char, f32), fn(i8) -> u128);",
    "enum E { A(u8) = 1, B { b: isize } = 2, C }",
    "union U { a: u8, b: f64 }",
    "type A = ::core::option::Option<u8>;",
    "type A<const N: u8> = [bool; 3];",
    // Generics named like primitives, and items named so.
    "struct S<u8> { a: u8 }",
    "struct S<T, u8> { a: (T, u8) }",
    "struct S<const N: u8> { a: [u8; N] }",
    "struct S<const u8: usize> { a: u8, b: [u8; u8] }",
    "struct S<const Vec: usize>(Vec<u8>);",
    "struct u8 { a: u8 }",
    "struct S<const N: u8 = 3, const M: bool = true>;",
    // Const parameters of every primitive type.
    "struct S<const N: char>;",
    "struct S<const N: f32>;",
    "struct S<const N: f64, const M: str>;",
    "struct S<const N: ::core::primitive::u8>;",
    // Traits: methods, associated items and bounds.
    "trait Tr { fn f(&self, a: u8) -> bool; fn g(&self) -> &str; }",
    "trait Tr { fn f<const N: u8>(&self) -> [u8; N]; }",
    "trait Tr { fn f<const N: f32>(&self); }",
    "trait Tr { const C: u8; const D: u16 = 3; }",
    "trait Tr { type A: ::core::convert::Into<u8> = u8; }",
    "trait Tr { type G<const N: u8>; }",
    "trait Tr { const C<const N: u8>: u8; }",
    "trait Tr<T = u8> { fn f(&self, t: T); }",
    "trait Tr<const N: i64 = 3> { fn f(&self) -> [i64; N]; }",
    "trait Tr { fn f<F: ::core::ops::Fn(u8) -> u16>(&self, f: F) -> u32 where F: ::core::marker::Sized; }",
    "trait Tr { fn f<I: ::core::iter::Iterator<Item = i32>>(&self, i: I); }",
    "trait Tr { fn f(&self, g: fn(u8, bool) -> char); }",
    "struct S<T: ::core::convert::From<u8>> where T: ::core::ops::Add<u16, Output = u32> { a: T }",
    "struct S<'a>(&'a u8, &'a mut str);",
    "trait Tr { fn f(&self) -> u8 { helper::<u16>() } }",
    "struct S { a: Local, b: u8 }",
    // Raw names, names with arguments, a primitive in a bound.
    "struct S { a: r#u8, b: u8 }",
    "struct S<T: u8>(T);",
    "struct S { a: u8<u16> }",
    // The same names used again (as a type, as a trait, raw, with arguments), and a module.
    "struct S { a: u8, b: ::core::primitive::u8 }",
    "struct S<T>(T) where T: Sized;",
    "struct S<T>(::std::boxed::Box<T>) where T: ?Sized;",
    "struct S<T: TryInto<u8>>(T);",
    "struct S { a: TryFrom }",
    "struct S { a: Future }",
    "trait Tr: Future {}",
    "struct S<T: marker::Sized>(T);",
    "struct S<T: self::Sized>(T);",
    "struct S { a: Vec::Item }",
    "struct S { a: r#Vec<u8> }",
    "struct S<T: r#Clone>(T);",
    "struct S { a: r#u8 }",
    "struct S<T: Clone> { a: Option<T>, b: Option<T>, c: Vec<u8>, d: Vec<u8> }",
    "trait Tr: Clone { fn f(&self, a: Option<u8>) -> Option<u8> where Self: Sized + Clone; }",
    "trait Tr { fn f<T: Clone>(&self, a: Clone) -> Clone; fn g<T: Clone>(&self); }",
    "struct S { a: u8, b: u8, c: [u8; 2] }",
    "struct S<T: u8> { a: u8, b: u8 }",
    "struct S<T: Sized> { a: u8, b: T, c: u8 }",
    "struct S { a: u8, b: r#u8, c: u8 }",
    "struct S { a: r#u8, b: u8, c: r#u8 }",
    "struct S { a: Vec<u8>, b: r#Vec<u8> }",
    "struct S<T: Clone + r#Clone>(T);",
    "struct S<const N: u8, const M: r#u8>;",
    "struct S { a: u8, b: u8<u16> }",
    "struct S { a: Vec, b: Vec<Vec> }",
    "struct S { a: Rel, b: Rel, c: u8 }",
    "trait Tr: Rel { fn f(&self) -> Rel where Self: Rel; }",
    "mod m { struct S { a: Local } }",
];

#[test]
fn smoke_on_the_shapes_of_the_old_lists() {
    let t = Instant::now();
    let combos = options_of(&[
        Opts::new(true, false, false),
        Opts::new(true, true, false),
        Opts::new(false, false, false),
        Opts::new(true, false, true),
        Opts::new(false, false, true),
    ]);
    let mut st = Stats::default();
    let mut distinct = BTreeSet::new();
    for src in SHAPES {
        let it: Item = syn::parse_str(src).unwrap_or_else(|e| panic!("{}: {}", e, src));
        assert!(distinct.insert(*src), "{} is in the list twice", src);
        run_item(&it, &combos, &mut st);
    }
    println!(
        "shapes: {} items, {:?}, {:?}",
        SHAPES.len(),
        st,
        t.elapsed()
    );
    st.assert_clean("the shapes");
    // Only `fn f() {}` is refused, for its kind.
    assert_eq!(st.refused, combos.len(), "{:?}", st);
    assert!(st.accepted > st.runs / 2, "{:?}", st);
    assert!(st.rejected > st.runs / 10, "{:?}", st);
}
