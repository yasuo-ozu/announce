//! Doc attributes in the payload: removed by default, kept with `docs = true`,
//! in the item that is emitted always. The definitions are in
//! `announce_tests::defs::docs` (`#![deny(missing_docs)]`), which is not built with
//! `cfg(test)`; this file is.

use announce_tests::defs::docs as d;

macro_rules! capture {
    (@announce_format "1" [$($l:tt)*] $($t:tt)*) => {
        pub const OUT: &str = stringify!($($t)*);
    };
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect()
}

mod plain {
    use super::d;
    d::Plain! { [d::Plain!, capture!] }
}
mod choice {
    use super::d;
    d::Choice! { [d::Choice!, capture!] }
}
mod tr {
    use super::d;
    d::Tr! { [d::Tr!, capture!] }
}
mod inner {
    use super::d;
    d::inner! { [d::inner!, capture!] }
}
mod kept {
    use super::d;
    d::Kept! { [d::Kept!, capture!] }
}
mod kept_mod {
    use super::d;
    d::kept_mod! { [d::kept_mod!, capture!] }
}
mod with_derive {
    use super::d;
    d::WithDerive! { [d::WithDerive!, capture!] }
}
mod kept_with_derive {
    use super::d;
    d::KeptWithDerive! { [d::KeptWithDerive!, capture!] }
}
mod owned {
    use super::d;
    d::Owned! { [d::Owned!, capture!] }
}

/// No string doc anywhere in `out`; the list forms of `doc(..)` are not docs.
fn has_no_docs(out: &str) -> bool {
    !out.contains("#[doc=") && !out.contains("#![doc=")
}

#[test]
fn struct_payload_has_no_docs() {
    let out = norm(plain::OUT);
    assert!(has_no_docs(&out), "{}", out);
    for text in ["Docof", "cfg_attrdoc", "doc of"] {
        assert!(!out.contains(text), "{}", out);
    }
    // The shape is intact; the `cfg_attr` of the definer is evaluated (no `cfg(test)`
    // there), so its `doc = ..` is a doc and goes, its `doc(hidden)` stays.
    assert!(
        out.contains(
            "pubstructPlain<T>{puba:T,#[doc(hidden)]pubb:u8,pubc:u8,#[doc(hidden)]pubd:u8,}"
        ),
        "{}",
        out
    );
    // `doc(alias = ..)` on the item stays. `#[derive]` is not there: it is below
    // `#[announce]` in the source, and the runner that makes the announcement is below
    // it, so it has expanded (and rustc has taken it off the item) when the announcement
    // is made.
    assert!(
        out.contains("{#[doc(alias=\"plain_alias\")]pubstructPlain"),
        "{}",
        out
    );
    assert!(!out.contains("#[derive"), "{}", out);
    assert!(!out.contains("#[cfg"), "{}", out);
}

#[test]
fn enum_payload_has_no_docs() {
    let out = norm(choice::OUT);
    assert!(has_no_docs(&out), "{}", out);
    assert!(out.ends_with("{pubenumChoice{A,B(u8),}}"), "{}", out);
}

#[test]
fn trait_payload_has_no_docs() {
    let out = norm(tr::OUT);
    assert!(has_no_docs(&out), "{}", out);
    assert!(
        out.ends_with(
            "{pubtraitTr{constK:u8;typeA;#[doc(alias=\"method_alias\")]fnf(&self)->u8{1}}}"
        ),
        "{}",
        out
    );
}

#[test]
fn inline_mod_payload_has_no_docs_also_inner_ones() {
    let out = norm(inner::OUT);
    assert!(has_no_docs(&out), "{}", out);
    assert!(!out.contains("Inner"), "{}", out);
    assert!(!out.contains("Blockdoc"), "{}", out);
    // The inner `#![doc(alias = ..)]` is not a string doc: it stays.
    assert!(
        out.ends_with(
            "{pubmodinner{#![doc(alias=\"inner_alias\")]pubstructNested{pubn:u8,}pubfnthree()->u8{3}}}"
        ),
        "{}",
        out
    );
}

#[test]
fn owned_attributes_and_docs() {
    // The payload keeps `#[rules(skip)]` and loses the docs.
    let out = norm(owned::OUT);
    assert!(has_no_docs(&out), "{}", out);
    assert!(
        out.ends_with("{pubstructOwned{#[rules(skip)]puba:u8,pubb:u8,}}"),
        "{}",
        out
    );
}

#[test]
fn docs_true_keeps_the_docs() {
    let out = norm(kept::OUT);
    assert!(
        out.ends_with(
            "{#[doc=\"DocofKept,whosedocsstayinthepayload.\"]pubstructKept{#[doc=\"Docofk.\"]pubk:u8,}}"
        ),
        "{}",
        out
    );
    // Every kind of position: item, inner attribute, nested item.
    let out = norm(kept_mod::OUT);
    for text in [
        "#[doc=\"DocofKeptMod.\"]",
        "#![doc=\"Innerdocofkept_mod.\"]",
        "#[doc=\"DocofInside.\"]",
    ] {
        assert!(out.contains(text), "{} in {}", text, out);
    }
}

#[test]
fn an_item_with_a_derive_strips_docs_unless_asked() {
    // The runner makes the trampoline of an item with a derive: the same payload.
    let out = norm(with_derive::OUT);
    assert!(has_no_docs(&out), "{}", out);
    assert!(out.ends_with("{pubstructWithDerive{puba:u8,}}"), "{}", out);
    assert!(!out.contains("#[derive"), "{}", out);
    let out = norm(kept_with_derive::OUT);
    assert!(
        out.ends_with(
            "{#[doc=\"DocofKeptWithDerive.\"]pubstructKeptWithDerive{#[doc=\"Docofa.\"]puba:u8,}}"
        ),
        "{}",
        out
    );
    assert!(
        !out.contains("#[announce") && !out.contains("#[derive"),
        "{}",
        out
    );
}

#[test]
fn checks_get_the_payload() {
    let plain = norm(d::checked::plain::CHECKED);
    assert_eq!(plain, "pubstructChecked{puba:u8,}");
    // The doc comments reach the check as the compiler wrote them, `r"..."`.
    let kept = norm(d::checked::kept::CHECKED).replace("r\"", "\"");
    assert_eq!(
        kept,
        "#[doc=\"DocofChecked.\"]pubstructChecked{#[doc=\"Docofa.\"]puba:u8,}"
    );
}

#[test]
fn the_emitted_items_keep_their_docs() {
    // `#![deny(missing_docs)]` in the definitions already makes the crate fail to
    // build when a doc is lost. Here the items are used, so they are emitted.
    let p = d::Plain {
        a: 1u8,
        b: 2,
        c: 3,
        d: 4,
    };
    assert_eq!((p.a, p.b, p.c, p.d), (1, 2, 3, 4));
    assert!(matches!(d::Choice::B(1), d::Choice::B(1)));
    assert_eq!(d::inner::three(), 3);
    assert_eq!(d::inner::Nested { n: 1 }.n, 1);
    assert_eq!(d::Owned { a: 1, b: 2 }.a, 1);
    assert_eq!(d::Kept { k: 1 }.k, 1);
    let _ = (
        d::kept_mod::Inside,
        d::WithDerive { a: 1 },
        d::KeptWithDerive { a: 1 },
    );
}

#[test]
fn the_repeater_module_needs_no_docs() {
    // `defs::strict_docs` calls `define_repeater!` directly, in a module that denies
    // `missing_docs`: the crate would not build if the module of the repeater lacked
    // `#[allow(missing_docs)]`. Here its traits are used.
    use announce_tests::defs::strict_docs::__strict_docs_repeater::{Repeater0, Repeater16};

    struct Host;
    impl Repeater0<u8, 0> for Host {
        type Type = u16;
    }
    impl Repeater16<u8, 0> for Host {
        type Type = [u8; 3];
    }
    fn size_0<H: Repeater0<u8, 0>>() -> usize
    where
        H::Type: Sized,
    {
        std::mem::size_of::<H::Type>()
    }
    fn size_16<H: Repeater16<u8, 0>>() -> usize
    where
        H::Type: Sized,
    {
        std::mem::size_of::<H::Type>()
    }
    assert_eq!((size_0::<Host>(), size_16::<Host>()), (2, 3));
}
