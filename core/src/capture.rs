//! The capture dummy that an announcement emits next to the item, and the hidden
//! `Capture` derive that reads it and emits the trampoline.

use crate::format::OwnedAttrs;
use crate::options::Options;
use crate::{generate, scan, sentinel, timing, tokens};
use proc_macro2::{Ident, Span, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::{Error, Result, Token};
use template_quote::{quote, ToTokens};

/// What an announcement expands to once the attribute names that its checks own are known
/// (`owned`; empty without checks): the item and the capture dummy.
///
/// The derive sees the copy with every nested cfg evaluated in this crate, then `remove` deletes
/// the dummy. Without owned attributes the item is emitted here, as written. With owned
/// attributes it is the derive that emits it, from its cfg-evaluated copy and without them.
///
/// `sentinel` is the kind of sentinel that the announcement emitted next to the item, if it did:
/// the derive then emits a stand-in for what the sentinel needs if it fails, so that the error
/// it reports is not followed by the one of the sentinel.
pub(crate) fn capture_output(
    opts: &Options,
    attr: &TokenStream,
    item: TokenStream,
    random: u64,
    owned: &OwnedAttrs,
    sentinel: Option<sentinel::Sentinel>,
) -> TokenStream {
    let announce = opts.announce();
    let cap = Ident::new(
        &format!("__AnnounceCap_{}", tokens::hex(random)),
        Span::call_site(),
    );
    let random_lit = syn::LitInt::new(&format!("{}u64", random), Span::call_site());
    let emit_item = opts.mock.is_none() && opts.emit_item && owned.is_empty();
    let names = owned.names();
    let owned_arg = (!owned.is_empty()).then(|| quote! { [ #(#names),* ] ; });
    let sentinel_arg = sentinel.map(|s| {
        let word = Ident::new(s.capture_word(), Span::call_site());
        quote! { #word ; }
    });
    quote! {
        #(if emit_item) { #item }
        #[derive(#announce::__private::Capture)]
        #[__announce(#random_lit; #sentinel_arg #owned_arg #attr)]
        #[#announce::__private::remove]
        #[allow(dead_code, non_camel_case_types)]
        enum #cap { V = { #item 0 } }
    }
}

/// Arguments of the hidden `#[__announce(RANDOM; [SENTINEL;] [OWNED;] OPTIONS)]` helper attribute
/// that `#[announce]` puts on the capture dummy. `SENTINEL` is the word of the sentinel, if there
/// is one. `OWNED` is a bracketed, comma-separated list of the attribute names that the checks
/// own; it is left out when there are none.
pub(crate) struct CaptureArgs {
    pub(crate) random: u64,
    pub(crate) sentinel: Option<crate::sentinel::Sentinel>,
    pub(crate) owned: crate::format::OwnedAttrs,
    pub(crate) opts: Options,
}

impl Parse for CaptureArgs {
    fn parse(input: ParseStream) -> Result<Self> {
        let lit: syn::LitInt = input.parse()?;
        input.parse::<Token![;]>()?;
        let mut sentinel = None;
        if input.peek(syn::Ident) && input.peek2(Token![;]) {
            let word: Ident = input.parse()?;
            sentinel = Some(
                crate::sentinel::Sentinel::from_capture_word(&word.to_string())
                    .ok_or_else(|| Error::new(word.span(), "announce: malformed capture dummy"))?,
            );
            input.parse::<Token![;]>()?;
        }
        let owned = if input.peek(syn::token::Bracket) {
            let content;
            syn::bracketed!(content in input);
            let names: syn::punctuated::Punctuated<Ident, Token![,]> =
                syn::punctuated::Punctuated::parse_terminated(&content)?;
            input.parse::<Token![;]>()?;
            crate::format::OwnedAttrs::from_idents(names)
        } else {
            crate::format::OwnedAttrs::new()
        };
        Ok(CaptureArgs {
            random: lit.base10_parse()?,
            sentinel,
            owned,
            opts: input.parse()?,
        })
    }
}

/// What the `Capture` derive reads from the capture dummy: the arguments of `#[__announce(..)]`
/// and the tokens of the item, if it is still there (it is gone when it was `#[cfg]`'d out).
struct Dummy {
    args: CaptureArgs,
    item: Option<TokenStream>,
}

/// Reads the dummy `#[__announce(ARGS)] .. enum Cap { V = { ITEM 0 } }` from its top-level
/// tokens, without parsing it. `None` if it has another shape.
fn scan_dummy(input: TokenStream) -> Option<(TokenStream, Option<TokenStream>)> {
    use proc_macro2::{Delimiter, TokenTree};
    let mut it = input.into_iter().peekable();
    let mut args = None;
    while matches!(it.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
        it.next();
        let group = match it.next()? {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket => g,
            _ => return None,
        };
        let mut inner = group.stream().into_iter();
        if matches!(inner.next(), Some(TokenTree::Ident(i)) if i == "__announce") {
            match inner.next() {
                Some(TokenTree::Group(a))
                    if a.delimiter() == Delimiter::Parenthesis && inner.next().is_none() =>
                {
                    args = Some(a.stream())
                }
                _ => return None,
            }
        }
    }
    if !matches!(it.next()?, TokenTree::Ident(i) if i == "enum") {
        return None;
    }
    if !matches!(it.next()?, TokenTree::Ident(_)) {
        return None;
    }
    let body = match it.next()? {
        TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => g,
        _ => return None,
    };
    if it.next().is_some() {
        return None;
    }
    let mut variant = body.stream().into_iter();
    if !matches!(variant.next()?, TokenTree::Ident(_)) {
        return None;
    }
    if !matches!(variant.next()?, TokenTree::Punct(p) if p.as_char() == '=') {
        return None;
    }
    let block = match variant.next()? {
        TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => g,
        _ => return None,
    };
    if variant.next().is_some() {
        return None;
    }
    let mut tts: Vec<TokenTree> = block.stream().into_iter().collect();
    match tts.pop()? {
        TokenTree::Literal(l) if l.to_string() == "0" => {}
        _ => return None,
    }
    let item = if tts.is_empty() {
        None
    } else {
        Some(tts.into_iter().collect())
    };
    Some((args?, item))
}

/// The same with `syn`, for a dummy of another shape than [`scan_dummy`] knows.
fn read_dummy_with_syn(input: TokenStream) -> syn::Result<Dummy> {
    let di: syn::DeriveInput = syn::parse2(input)?;
    let attr = di
        .attrs
        .iter()
        .find(|a| a.path().is_ident("__announce"))
        .ok_or_else(|| {
            syn::Error::new_spanned(
                &di.ident,
                "announce: missing #[__announce] on capture dummy",
            )
        })?;
    let args: CaptureArgs = attr.parse_args()?;
    let expr = match &di.data {
        syn::Data::Enum(e) => e
            .variants
            .first()
            .and_then(|v| v.discriminant.as_ref())
            .map(|d| &d.1),
        _ => None,
    };
    let stmts = match expr {
        Some(syn::Expr::Block(b)) => &b.block.stmts,
        _ => {
            return Err(syn::Error::new_spanned(
                &di.ident,
                "announce: malformed capture dummy",
            ))
        }
    };
    // The copy is gone when the item itself was `#[cfg]`'d out.
    let item = stmts.iter().find_map(|s| match s {
        syn::Stmt::Item(i) => Some(i.to_token_stream()),
        _ => None,
    });
    Ok(Dummy { args, item })
}

fn read_dummy(input: TokenStream) -> syn::Result<Dummy> {
    match scan_dummy(input.clone()) {
        Some((args, item)) => Ok(Dummy {
            args: syn::parse2(args)?,
            item,
        }),
        None => read_dummy_with_syn(input),
    }
}

/// The body of the hidden `Capture` derive that `#[announce]` expands to. Not part of the API.
///
/// The item is parsed here, once: everything else is done on that tree and on the tokens it
/// prints.
#[doc(hidden)]
pub fn capture(input: TokenStream) -> syn::Result<TokenStream> {
    let mut t = timing::Timer::new("capture");
    let dummy = read_dummy(input)?;
    t.step("read");
    let tokens = match dummy.item {
        Some(tokens) => tokens,
        None => return Ok(TokenStream::new()),
    };
    let args = dummy.args;
    let item: syn::Item = match syn::parse2(tokens.clone()) {
        Ok(item) => item,
        // If the announcement has a sentinel, what it needs stands in for the trampoline.
        Err(e) => match (args.sentinel, scan::head(&tokens)) {
            (Some(sentinel), Ok(head)) => {
                let mut out = e.to_compile_error();
                out.extend(sentinel::sentinel_stub(
                    sentinel,
                    &head.ident,
                    &args.opts,
                    args.random,
                ));
                return Ok(out);
            }
            _ => return Err(e),
        },
    };
    let ident = generate::ident_vis(&item).ok().map(|(i, _)| i);
    t.subject(|| ident.as_ref().map_or_else(String::new, |i| i.to_string()));
    t.step("parse");
    let prep = generate::prepare(item, Some(tokens), &args.opts, &args.owned);
    t.step("strip");
    Ok(
        match generate::emit(&prep, &args.opts, args.random, &args.owned, &mut t) {
            Ok(generated) => generated,
            Err(e) => {
                let mut out = e.to_compile_error();
                out.extend(generate::real_item(&prep, &args.opts, &args.owned));
                if let (Some(sentinel), Some(ident)) = (args.sentinel, &ident) {
                    out.extend(sentinel::sentinel_stub(
                        sentinel,
                        ident,
                        &args.opts,
                        args.random,
                    ));
                }
                out
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{derive_input, norm, ts};

    #[test]
    fn capture_arguments_read_the_owned_names() {
        let with: CaptureArgs =
            syn::parse2(ts("5u64; [a, b]; announce = ::l::announce, c::check")).unwrap();
        assert_eq!(with.random, 5);
        assert_eq!(
            with.owned
                .names()
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(
            norm(&with.opts.to_token_stream()),
            "announce=::l::announce,c::check"
        );
        let without: CaptureArgs = syn::parse2(ts("5u64; c::check")).unwrap();
        assert!(without.owned.is_empty());
        assert_eq!(norm(&without.opts.to_token_stream()), "c::check");
    }

    // ---- the capture dummy, read without a parse ----------------------------

    const DUMMY_ARGS: &str = "7u64; announce = ::l::announce";

    #[test]
    fn the_dummy_is_read_from_its_top_level_tokens() {
        let (args, item) =
            scan_dummy(derive_input(DUMMY_ARGS, "pub struct S { pub a: u8 }")).unwrap();
        assert_eq!(norm(&args), "7u64;announce=::l::announce");
        assert_eq!(norm(&item.unwrap()), "pubstructS{puba:u8}");
        // An item that was `#[cfg]`'d out leaves the block with the `0` only.
        let (_, item) = scan_dummy(derive_input(DUMMY_ARGS, "")).unwrap();
        assert!(item.is_none());
        // Other shapes are not read (the code then parses the dummy).
        for bad in [
            "struct S;",
            "enum E { V = 1 }",
            "enum E { V = { 1 } }",
            "enum E { V = { S } }",
            "#[__announce] enum E { V = { 0 } }",
            "#[__announce(1u64;)] enum E { V = { S 1 } }",
        ] {
            assert!(scan_dummy(ts(bad)).is_none(), "{}", bad);
        }
    }

    #[test]
    fn a_dummy_of_another_shape_is_read_with_syn() {
        // `pub`: the scan does not know it, `syn::DeriveInput` does.
        let input = ts(
            "#[__announce(7u64; announce = ::l::announce)] pub enum Cap { V = { pub struct S; 0 } }",
        );
        assert!(scan_dummy(input.clone()).is_none());
        let d = read_dummy(input).unwrap();
        assert_eq!(d.args.random, 7);
        assert_eq!(norm(&d.item.unwrap()), "pubstructS;");
        let e = read_dummy(ts("pub enum Cap { V = { 0 } }")).err().unwrap();
        assert!(e.to_string().contains("missing #[__announce]"), "{}", e);
    }

    #[test]
    fn capture_emits_what_the_derive_emits() {
        let out = norm(&capture(derive_input(DUMMY_ARGS, "pub struct S { pub a: u8 }")).unwrap());
        assert!(out.contains("macro_rules!__announce_S_"), "{}", out);
        assert!(out.contains("::l::announce::AnnounceforS{}"), "{}", out);
        // The item itself is not part of it: `#[announce]` emitted it.
        assert!(!out.starts_with("pubstruct"), "{}", out);
        assert!(capture(derive_input(DUMMY_ARGS, "")).unwrap().is_empty());
        assert!(capture(derive_input(DUMMY_ARGS, "pub struct S { pub a: }")).is_err());
    }

    #[test]
    fn capture_lists_the_checks_and_does_not_call_them() {
        // The checks ran when `#[announce]` sent them the query. The derive only lists them in
        // `META`, after the item has lost its `#[cfg]`s.
        let args = "7u64; [my_lib]; announce = ::l::announce, c::check(1), d";
        let out = norm(
            &capture(derive_input(
                args,
                "pub struct S { #[my_lib] pub a: u8, #[cfg(a)] pub b: u8 }",
            ))
            .unwrap(),
        );
        assert!(!out.contains("check!") && !out.contains("d!{"), "{}", out);
        assert!(out.contains("=>[c::check(1),d,attrs(my_lib)]{"), "{}", out);
        // The same without owned attributes.
        let args = "7u64; announce = ::l::announce, c::check(1)";
        let out = norm(&capture(derive_input(args, "pub struct S { pub a: u8 }")).unwrap());
        assert!(
            !out.contains("check!") && out.contains("=>[c::check(1)]{"),
            "{}",
            out
        );
    }

    #[test]
    fn capture_keeps_the_real_item_next_to_its_error() {
        // With owned attributes the derive emits the item, so an error is followed by the item
        // (without the owned attributes and the cfgs).
        let args = "7u64; [my_lib]; announce = ::l::announce";
        let out = norm(
            &capture(derive_input(
                args,
                "pub struct S { #[my_lib] #[cfg(a)] pub a: Local, pub b: u8 }",
            ))
            .unwrap(),
        );
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        assert!(out.ends_with("pubstructS{puba:Local,pubb:u8}"), "{}", out);
        // Without owned names `#[announce]` emitted it: the error only.
        let out =
            norm(&capture(derive_input(DUMMY_ARGS, "pub struct S { pub a: Local }")).unwrap());
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        assert!(!out.contains("pubstructS"), "{}", out);
    }

    #[test]
    fn the_capture_arguments_read_the_sentinel() {
        use sentinel::Sentinel;
        let with: CaptureArgs =
            syn::parse2(ts("5u64; sentinel_impl; [a]; announce = ::l::announce")).unwrap();
        assert_eq!(with.sentinel, Some(Sentinel::Impl));
        assert_eq!(with.owned.names().len(), 1);
        let with: CaptureArgs = syn::parse2(ts("5u64; sentinel_macro; c::check")).unwrap();
        assert_eq!(with.sentinel, Some(Sentinel::Macro));
        assert_eq!(norm(&with.opts.to_token_stream()), "c::check");
        let without: CaptureArgs = syn::parse2(ts("5u64; c::check")).unwrap();
        assert_eq!(without.sentinel, None);
        assert!(syn::parse2::<CaptureArgs>(ts("5u64; sentinel_cake; c::check")).is_err());
        let out = norm(&capture_output(
            &Options::default(),
            &TokenStream::new(),
            ts("pub struct S;"),
            5,
            &OwnedAttrs::new(),
            Some(sentinel::Sentinel::Macro),
        ));
        assert!(
            out.contains("#[__announce(5u64;sentinel_macro;)]"),
            "{}",
            out
        );
    }

    #[test]
    fn capture_leaves_what_the_sentinel_needs_next_to_its_error() {
        let args = "7u64; sentinel_impl; announce = ::l::announce";
        for body in ["pub struct S { pub a: Local }", "pub struct S { pub a: }"] {
            let out = norm(&capture(derive_input(args, body)).unwrap());
            assert!(
                out.starts_with("::core::compile_error!"),
                "{}: {}",
                body,
                out
            );
            assert!(
                out.ends_with("impl::l::announce::AnnounceforS{}"),
                "{}: {}",
                body,
                out
            );
        }
        let args = "7u64; sentinel_macro; announce = ::l::announce, macro_name = N";
        for body in [
            "pub trait S { fn f(&self) -> Local; }",
            "pub trait S { fn }",
        ] {
            let out = norm(&capture(derive_input(args, body)).unwrap());
            assert!(
                out.starts_with("::core::compile_error!"),
                "{}: {}",
                body,
                out
            );
            assert!(
                out.contains(
                    "macro_rules!__announce_stub_0000000000000007{($(@announce_format\"2\")?@__announce_exists)=>{};}"
                ) && out.ends_with("use__announce_stub_0000000000000007asN;"),
                "{}: {}",
                body,
                out
            );
        }
        let out =
            norm(&capture(derive_input(DUMMY_ARGS, "pub struct S { pub a: Local }")).unwrap());
        assert!(
            !out.contains("Announce") && !out.contains("__announce_exists"),
            "{}",
            out
        );
        let args = "7u64; sentinel_macro; announce = ::l::announce";
        assert!(capture(derive_input(args, "")).unwrap().is_empty());
    }
}
