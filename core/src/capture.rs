//! The capture dummy that an announcement emits next to the item, and the hidden
//! `Capture` derive that reads it and emits the trampoline.

use crate::runner::RunnerArgs;
use crate::{generate, scan, sentinel, timing, tokens};
use proc_macro2::{Ident, Span, TokenStream};
use syn::parse::{ParseStream, Parser};
use syn::{Error, Result, Token};
use template_quote::quote;

/// What an announcement expands to once the attribute names that its checks own are known
/// (`args.owned`; empty without checks): the item and the capture dummy.
///
/// The derive sees the copy with every nested cfg evaluated in this crate, then `remove` deletes
/// the dummy. Without owned attributes the item is emitted here, as written. With owned
/// attributes it is the derive that emits it, from its cfg-evaluated copy and without them.
///
/// The dummy carries `args` as the runner does (`#[__announce(RANDOM; ARGS)]`). Its sentinel is
/// the kind of sentinel that the announcement emitted next to the item, if it did: the derive
/// then emits a stand-in for what the sentinel needs if it fails, so that the error it reports
/// is not followed by the one of the sentinel.
pub(crate) fn capture_output(args: &RunnerArgs, item: TokenStream, random: u64) -> TokenStream {
    let announce = args.opts.announce();
    let cap = Ident::new(
        &format!("__AnnounceCap_{}", tokens::hex(random)),
        Span::call_site(),
    );
    let random_lit = syn::LitInt::new(&format!("{}u64", random), Span::call_site());
    let emit_item = args.opts.mock.is_none() && args.opts.emit_item && args.owned.is_empty();
    quote! {
        #(if emit_item) { #item }
        #[derive(#announce::__private::Capture)]
        #[__announce(#random_lit; #args)]
        #[#announce::__private::remove]
        #[allow(dead_code, non_camel_case_types)]
        enum #cap { V = { #item 0 } }
    }
}

/// The arguments of the hidden `#[__announce(RANDOM; ARGS)]` helper attribute that
/// `#[announce]` puts on the capture dummy: the number of the announcement, and the arguments
/// of a runner (they have the same encoding).
fn read_args(args: TokenStream) -> Result<(u64, RunnerArgs)> {
    let (random, rest) = (|input: ParseStream| -> Result<(u64, TokenStream)> {
        let lit: syn::LitInt = input.parse()?;
        input.parse::<Token![;]>()?;
        Ok((lit.base10_parse()?, input.parse()?))
    })
    .parse2(args)?;
    Ok((random, RunnerArgs::read(rest)?))
}

/// Reads the dummy `#[__announce(ARGS)] .. enum Cap { V = { ITEM 0 } }` from its top-level
/// tokens, without parsing it. `None` if it has another shape: only [`capture_output`] makes the
/// dummy, in the shape that this reads.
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

/// The error for an input that [`scan_dummy`] does not read.
const UNREAD: &str = "announce: the hidden derive `Capture` got its input in a form it does not \
     read. It is not meant to be used by hand: `#[announce]` emits it, with its input. If you \
     did not write it, please report this with the output of `rustc --version`";

/// The body of the hidden `Capture` derive that `#[announce]` expands to. Not part of the API.
///
/// The item is parsed here, once: everything else is done on that tree and on the tokens it
/// prints.
#[doc(hidden)]
pub fn capture(input: TokenStream) -> syn::Result<TokenStream> {
    let mut t = timing::Timer::new("capture");
    let (args, item) = scan_dummy(input).ok_or_else(|| Error::new(Span::call_site(), UNREAD))?;
    let (random, args) = read_args(args)?;
    t.step("read");
    let tokens = match item {
        Some(tokens) => tokens,
        None => return Ok(TokenStream::new()),
    };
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
                    random,
                ));
                return Ok(out);
            }
            _ => return Err(e),
        },
    };
    let ident = generate::ident_vis(&item).ok().map(|(i, _)| i);
    t.subject(|| ident.as_ref().map_or_else(String::new, |i| i.to_string()));
    t.step("parse");
    let prep = generate::prepare(item, tokens, &args.opts, &args.owned);
    t.step("strip");
    Ok(
        match generate::emit(&prep, &args.opts, random, &args.owned, &mut t) {
            Ok(generated) => generated,
            Err(e) => {
                let mut out = e.to_compile_error();
                out.extend(generate::real_item(&prep, &args.opts, &args.owned));
                if let (Some(sentinel), Some(ident)) = (args.sentinel, &ident) {
                    out.extend(sentinel::sentinel_stub(sentinel, ident, &args.opts, random));
                }
                out
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::OwnedAttrs;
    use crate::options::Options;
    use crate::sentinel::Sentinel;
    use crate::test_util::{derive_input, norm, ts};
    use template_quote::ToTokens;

    /// The version of the runner's arguments, which the dummy has first.
    const VERSION: &str = "__announce_format_version=\"2\"";

    #[test]
    fn the_arguments_of_the_dummy_are_a_random_number_and_those_of_a_runner() {
        let args = "5u64; __announce_format_version = \"2\", __announce_sentinel = \"impl\", \
                    __announce_owned(a, b), announce = ::l::announce, c::check";
        let (random, with) = read_args(ts(args)).unwrap();
        assert_eq!(random, 5);
        assert_eq!(with.sentinel, Some(Sentinel::Impl));
        let names: Vec<String> = with.owned.names().iter().map(|n| n.to_string()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(
            norm(&with.opts.to_token_stream()),
            "announce=::l::announce,c::check"
        );
        let (_, without) =
            read_args(ts("5u64; __announce_format_version = \"2\", c::check")).unwrap();
        assert!(without.owned.is_empty() && without.sentinel.is_none());
        assert_eq!(norm(&without.opts.to_token_stream()), "c::check");
        let (_, only) = read_args(ts("5u64; __announce_sentinel = \"macro\"")).unwrap();
        assert_eq!(only.sentinel, Some(Sentinel::Macro));
        for bad in [
            "5u64; __announce_sentinel = \"cake\", c::check",
            "5u64 c::check",
            "c::check",
            "",
        ] {
            assert!(read_args(ts(bad)).is_err(), "{}", bad);
        }
    }

    #[test]
    fn capture_output_writes_the_arguments_of_a_runner() {
        let args = RunnerArgs {
            owned: OwnedAttrs::new(),
            opts: Options::default(),
            sentinel: Some(Sentinel::Macro),
        };
        let out = norm(&capture_output(&args, ts("pub struct S;"), 5));
        assert!(
            out.contains(&format!(
                "#[__announce(5u64;{},__announce_sentinel=\"macro\")]",
                VERSION
            )),
            "{}",
            out
        );
        // The item is emitted next to the dummy without owned names, and only in it with them.
        assert!(out.starts_with("pubstructS;#[derive("), "{}", out);
        let owned = RunnerArgs {
            owned: OwnedAttrs::from_strs(&["my_lib"]),
            ..args
        };
        let out = norm(&capture_output(&owned, ts("pub struct S;"), 5));
        assert!(out.starts_with("#[derive("), "{}", out);
        assert!(out.contains("__announce_owned(my_lib)"), "{}", out);
    }

    #[test]
    fn the_derive_reads_the_dummy_that_capture_output_makes() {
        let args = RunnerArgs {
            owned: OwnedAttrs::from_strs(&["my_lib"]),
            opts: syn::parse2(ts("announce = ::l::announce, macro_name = N")).unwrap(),
            sentinel: Some(Sentinel::Macro),
        };
        let out = capture_output(
            &args,
            ts("pub trait S { #[my_lib] fn f(&self) -> Local; }"),
            7,
        );
        // `#[derive(..)]` is not part of what a derive macro receives.
        let input: TokenStream = out.into_iter().skip(2).collect();
        let out = norm(&capture(input).unwrap());
        // The random number, the sentinel, the macro name (an option) and the owned names (the
        // item is emitted without its owned attribute) are all read.
        assert!(
            out.starts_with("::core::compile_error!")
                && out.contains("pubtraitS{fnf(&self)->Local;}")
                && !out.contains("my_lib")
                && out.contains("macro_rules!__announce_stub_0000000000000007")
                && out.ends_with("use__announce_stub_0000000000000007asN;"),
            "{}",
            out
        );
    }

    // ---- the capture dummy, read without a parse ----------------------------

    const DUMMY_ARGS: &str = "announce = ::l::announce";

    #[test]
    fn the_dummy_is_read_from_its_top_level_tokens() {
        let (args, item) =
            scan_dummy(derive_input(DUMMY_ARGS, "pub struct S { pub a: u8 }")).unwrap();
        assert_eq!(
            norm(&args),
            format!("7u64;{},announce=::l::announce", VERSION)
        );
        assert_eq!(norm(&item.unwrap()), "pubstructS{puba:u8}");
        // An item that was `#[cfg]`'d out leaves the block with the `0` only.
        let (_, item) = scan_dummy(derive_input(DUMMY_ARGS, "")).unwrap();
        assert!(item.is_none());
        // Other shapes are not read.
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
    fn a_dummy_of_another_shape_is_an_error_that_says_so() {
        // `pub`: the scan does not know it. The derive reports it; it does not guess.
        for input in [
            "#[__announce(7u64; announce = ::l::announce)] pub enum Cap { V = { pub struct S; 0 } }",
            "pub enum Cap { V = { 0 } }",
            "struct S;",
            "",
        ] {
            let e = capture(ts(input)).err().unwrap();
            let text = e.to_string();
            assert!(text.starts_with("announce: "), "{}", text);
            assert!(
                text.contains("got its input in a form it does not read")
                    && text.contains("not meant to be used by hand")
                    && text.contains("rustc --version"),
                "{}",
                text
            );
            assert!(norm(&e.to_compile_error()).starts_with("::core::compile_error!"));
        }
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
    fn capture_keeps_the_real_item_next_to_its_error() {
        // With owned attributes the derive emits the item, so an error is followed by the item
        // (without the owned attributes and the cfgs).
        let args = "__announce_owned(my_lib), announce = ::l::announce";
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
    fn capture_leaves_what_the_sentinel_needs_next_to_its_error() {
        let args = "__announce_sentinel = \"impl\", announce = ::l::announce";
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
        let args = "__announce_sentinel = \"macro\", announce = ::l::announce, macro_name = N";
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
        let args = "__announce_sentinel = \"macro\", announce = ::l::announce";
        assert!(capture(derive_input(args, "")).unwrap().is_empty());
    }
}
