//! The implementation behind `#[announce]`, as plain functions, and the helpers for
//! callbacks, checks and transformers. Do not depend on this
//! crate: go through [`announce`](https://docs.rs/announce), which re-exports
//! the public API as `announce::machinery`, `announce::format`, `announce::check` and
//! `announce::transform`.
//!
//! A proc-macro crate cannot export functions, so the code behind the macros
//! lives here, in an ordinary library. `announce-macros` is a thin wrapper
//! around it. The crate name and layout are not a stable interface.
//!
//! The generation is [`announce()`] and [`Options`] (`announce::machinery`); see their docs, and
//! `announce::machinery` for how a library uses them. [`format`](mod@format) is what callbacks
//! use (`announce::format`): the wire format of the calls that announce makes, the parser
//! [`format::Input`] of the tokens a trampoline sends, and the function [`format::callback()`].
//! [`check`] is what checks use (`announce::check`): the function [`check::checker()`] and the
//! query protocol. [`transform`] is what transformers use (`announce::transform`): the function
//! [`transform::transformer()`].

#![warn(unreachable_pub)]

mod capture;
pub mod check;
pub mod format;
mod generate;
mod leak;
mod options;
mod runner;
mod same_context;
mod scan;
mod sentinel;
#[cfg(test)]
mod test_util;
mod timing;
mod tokens;
pub mod transform;

use crate::format::OwnedAttrs;
use crate::leak::REPEATER_TRAITS;
use proc_macro2::{TokenStream, TokenTree};
use template_quote::{quote, ToTokens};
use type_leak::{DigitRepeater, Repeater};

use options::Parsed;
pub use options::{Check, Layout, Options};

// The bodies of the hidden macros of announce-macros (`finish!`, the `Capture` derive) and of
// `signature_only!`; a proc-macro crate cannot export functions.
#[doc(hidden)]
pub use capture::capture;
#[doc(hidden)]
pub use check::finish::{finish, try_finish};
#[doc(hidden)]
pub use transform::macro_entry::signature_only_macro;

/// Does what `#[announce(attr)]` does to `item`.
///
/// `attr` holds the tokens inside the parentheses of the attribute
/// (`macro_name = Name, my_lib::check`), and `item` the item the attribute is
/// on. The result replaces the item. It keeps the item as written (unless
/// `emit_item = false` or `mock`) and adds the code that emits the
/// trampoline `macro_rules!` and the other generated items. The item that the
/// trampoline holds has its `#[doc = ..]` attributes removed unless `docs = true`; the
/// emitted item keeps them, and so does the item that the checks get (see below).
///
/// With checks (`my_lib::check`) the result is not the item yet: it is the call of the first
/// check, with the query. The query holds the item, as it was written here (the `#[cfg]` inside it
/// is not evaluated, and the attribute macros below `#[announce]` have not expanded), and asks
/// every check which attributes it owns. Each check is called once, and runs on that item when it
/// answers (`check::checker`). The last element of the query is the hidden macro `finish!` of the
/// `announce` crate (`<crate path>::__private::finish!`), which expands to what is described
/// above. The item in the query has the parentheses that the groups of the fragments of a
/// `macro_rules!` stand for (`&'static (dyn A + B)`), as the checks cannot pass the groups on. See
/// the [`check`] module for the protocol.
///
/// A returned error is a syntax or type-context error of the same kind as
/// `#[announce]` reports. Here it comes back as a `compile_error!` invocation
/// in the returned tokens, so a proc macro can return the result as it is.
/// Use [`try_announce`] to get the [`syn::Error`] instead.
///
/// The generated code names the `announce` crate. See [`Options::announce()`] and
/// the `announce = ..` option.
///
/// If the item has other outer attributes, the result is not the trampoline yet: it is the
/// item with the hidden attribute macro `#[<crate path>::__private::__announce_runner(..)]`
/// (the *runner*) as its last attribute, which holds the options and generates the
/// trampoline when it expands, after every other attribute macro on the item (and drops
/// the item, with `mock` or `emit_item = false`), and, after the item, a *sentinel* that
/// fails at the definition if the runner never runs (a macro below that drops the attributes
/// of the item). If the item has the runner already (another announcement was expanded
/// first), the options are merged into it, with no sentinel. An item with no other attribute
/// that could expand (documentation and `repr` cannot) is announced at once, with no runner
/// and no sentinel. See [Several announcements on one
/// item](https://docs.rs/announce/latest/announce/attr.announce.html#several-announcements-on-one-item).
///
/// On an error in the options, the result starts with the `compile_error!`s, and goes on with the
/// announcement of the item with the options that could be read, so that the trampoline exists,
/// its uses compile, and the errors of the options are the only ones. The old `crate = path` is an
/// error, and is read as `announce = path` if `announce` is not given.
///
/// It is not announced, and the result is the `compile_error!`s and the item as written, when an
/// error is in `mock`, `emit_item`, `repeater` or `macro_name` (a key given twice with different values
/// included), or when a check or a `meta` entry has a name that announce uses in `META` (`mock`,
/// `type_leak`, `attrs`). There the output that the options mean is not known: a mock with a path
/// that cannot be read cannot be written, an item with relative types and no `repeater` has an
/// error at each of them, and a trampoline with the item's name may clash with the macro that
/// `macro_name` avoids. The item is left out too if the options ask for `mock = ..` or
/// `emit_item = false`. An item that `#[announce]` does not take is neither announced nor emitted:
/// the result is the errors of the options.
///
/// [`try_announce`] does not recover: it returns the error of the options.
pub fn announce(attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut t = timing::Timer::new("attribute");
    let parsed = Parsed::of(attr.clone());
    t.step("options");
    let error = match parsed.error {
        None => {
            return announce_item(parsed.options, item, t).unwrap_or_else(|e| e.to_compile_error())
        }
        Some(error) => error,
    };
    let mut out = error.to_compile_error();
    // The options and the kind of the item are all that can fail: when the item is one that
    // `#[announce]` takes, the error is one of the options.
    if scan::head(&item).is_ok() {
        if parsed.recovers {
            if let Ok(announced) = announce_item(parsed.options, item, t) {
                out.extend([announced]);
            }
        } else if !drops_item(&attr) {
            out.extend([item]);
        }
    }
    out
}

/// Whether the options ask for an item that is not emitted: `mock = ..` or `emit_item = false`.
/// The options may not parse, so the keys are looked for in the tokens.
fn drops_item(attr: &TokenStream) -> bool {
    let tts: Vec<TokenTree> = attr.clone().into_iter().collect();
    tts.windows(3).any(|w| match w {
        [TokenTree::Ident(key), TokenTree::Punct(eq), value] if eq.as_char() == '=' => {
            key == "mock"
                || (key == "emit_item" && matches!(value, TokenTree::Ident(v) if v == "false"))
        }
        _ => false,
    })
}

/// [`announce()`] with the error returned as a [`syn::Error`].
///
/// An error in the options is returned: the item is not announced.
///
/// The item is not parsed here: only its kind and name are read (`scan`), to
/// refuse what is not supported at once. Its syntax is validated once, by the parse of
/// the `Capture` derive that the runner (or this attribute, when it announces at once)
/// emits.
pub fn try_announce(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let mut t = timing::Timer::new("attribute");
    let opts: Options = syn::parse2(attr)?;
    t.step("options");
    announce_item(opts, item, t)
}

/// The announcement of `item` with the `opts` that were read, after the step `options` of the
/// timer `t`: what [`try_announce`] does next. It fails if the item is not one that `#[announce]`
/// takes.
fn announce_item(
    mut opts: Options,
    item: TokenStream,
    mut t: timing::Timer,
) -> syn::Result<TokenStream> {
    let head = scan::head(&item)?;
    t.subject(|| format!("{:?} {}", head.kind, head.ident));
    t.step("scan");
    // A check that an announcement above listed too ran in its query: it is not run again. The
    // runner merges the checks of both, so META lists it once all the same.
    opts.drop_checks(&runner::checks_run(&item));
    let attr = opts.to_token_stream();
    let random = tokens::random_u64();
    let out = if opts.checks.is_empty() {
        announce_now(&opts, &attr, item, random, &OwnedAttrs::new(), &head)
    } else {
        // The checks forward the query's tokens, which loses the groups without delimiters that
        // `macro_rules!` fragments make, so the item starts the query with the parentheses they
        // stand for.
        let item = generate::parenthesized(&item).unwrap_or(item);
        check::finish::query(&opts, &attr, &item, &head.ident, random, &opts.checks)
    };
    t.step("emit");
    Ok(out)
}

/// The announcement, once the attribute names that its checks own are known (`owned`: empty
/// without checks): the trampoline at once if nothing can expand after it, else the item with
/// the runner (see `runner`).
pub(crate) fn announce_now(
    opts: &Options,
    attr: &TokenStream,
    item: TokenStream,
    random: u64,
    owned: &OwnedAttrs,
    head: &scan::Head,
) -> TokenStream {
    if !runner::can_expand_after(&item, owned) {
        return capture::capture_output(opts, attr, item, random, owned, None);
    }
    runner::announce(opts, head, item, owned)
}

/// The body of the hidden attribute macro `#[<crate path>::__private::__announce_runner(args)]`,
/// which `#[announce]` puts last among the attributes of an item. See the docs of
/// `announce::announce` ("Several announcements on one item").
#[doc(hidden)]
pub fn run_announce(args: TokenStream, item: TokenStream) -> TokenStream {
    runner::run(args, item)
}

/// Does what `define_repeater!($path)` does: the definition of the repeater module, as type-leak
/// writes it ([`type_leak::Repeater::define`] of a [`type_leak::DigitRepeater`] with 17 traits).
///
/// ```
/// let out = announce_core::define_repeater("crate::__repeater".parse().unwrap());
/// let out = out.to_string();
/// assert!(out.contains("pub mod __repeater"), "{}", out);
/// assert!(out.contains("pub trait Repeater16"), "{}", out);
/// assert!(!out.contains("Repeater17"), "{}", out);
/// ```
///
/// `$path` is the path of the module in the crate that expands the macro: `crate::__repeater`, or
/// `crate::detail::__repeater` where the macro is in `pub mod detail`. `$crate::..` is accepted
/// too, for a `macro_rules!` that calls it. The path must be the module where the macro is
/// called: a copy in another crate reaches the traits by that path. A wrong path is a compile
/// error at the call: the module ends with a check of the path, and a path that cannot name the
/// module (a leading `::`, a first name other than `crate` or `$crate`, no name after `crate`,
/// arguments) is an error at the path. A path to nothing is an error at the path, and the path of
/// another repeater module is a mismatch of types.
///
/// The module is always `pub` and `#[doc(hidden)]`, so `missing_docs` does not ask for docs of its
/// traits. Its traits and the check, and what they need from the crate that
/// expands it, are in the docs of [`type_leak::Repeater::define`]. It also has a few hidden items
/// for the check of `Entry::same_context_check` (`format::Entry`): a probe, the type of a module,
/// the hash of a module path and `module_path!`. An error in the input comes back as a
/// `compile_error!` invocation; see [`try_define_repeater`] for a [`syn::Error`].
pub fn define_repeater(input: TokenStream) -> TokenStream {
    try_define_repeater(input).unwrap_or_else(|e| e.to_compile_error())
}

/// [`define_repeater()`] with the error returned as a [`syn::Error`].
pub fn try_define_repeater(input: TokenStream) -> syn::Result<TokenStream> {
    use syn::parse::Parser;
    const USAGE: &str = "announce: expected `define_repeater!(<path>)`, the path of the module \
                         in this crate, e.g. `define_repeater!(crate::__repeater)` (the old form \
                         `define_repeater!(pub Repeater)` is gone: the repeater is a module now)";
    let path = (|input: syn::parse::ParseStream| {
        let path: syn::Path = input
            .call(syn::Path::parse_mod_style)
            .map_err(|e: syn::Error| syn::Error::new(e.span(), USAGE))?;
        if !input.is_empty() {
            return Err(input.error(USAGE));
        }
        Ok(path)
    })
    .parse2(input)?;
    let mut definition = DigitRepeater::try_new(path, REPEATER_TRAITS)?.define()?;
    if let Some((_, items)) = &mut definition.content {
        items.extend(module_probe_items());
    }
    Ok(quote! { #definition })
}

/// The items that the check of `Entry::same_context_check` names through the repeater, so that
/// it needs no path to `announce` where it is emitted. The `module_path!` re-export is a path,
/// so it works in a `#[no_implicit_prelude]` module too. All are hidden.
fn module_probe_items() -> Vec<syn::Item> {
    vec![
        syn::parse_quote! {
            #[doc(hidden)]
            pub struct __AnnounceProbe<const ID: u64>;
        },
        syn::parse_quote! {
            #[doc(hidden)]
            pub struct __AnnounceModule<const HASH: u64>;
        },
        // FNV-1a over the bytes of the path; a `while` loop, as a `const fn` cannot use `for`.
        syn::parse_quote! {
            #[doc(hidden)]
            pub const fn __announce_module_hash(path: &str) -> u64 {
                let bytes = path.as_bytes();
                let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
                let mut at = 0;
                while at < bytes.len() {
                    hash ^= bytes[at] as u64;
                    hash = hash.wrapping_mul(0x0100_0000_01b3);
                    at += 1;
                }
                hash
            }
        },
        syn::parse_quote! {
            #[doc(hidden)]
            pub use ::core::module_path as __announce_module_path;
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{derive_input, norm, ts};

    /// Whether the output announces the item: it has the derive that makes the trampoline, or the
    /// runner that will (an item with other attributes), or the call of the first check.
    fn announced(out: &str) -> bool {
        out.contains("__private::Capture")
            || out.contains("__announce_runner")
            || out.contains("@announce_format")
    }

    #[test]
    fn an_error_in_the_options_announces_the_item_with_the_options_that_were_read() {
        let item = ts("pub struct S { pub a: u8 }");
        let with_item = |out: &str| out.contains("pubstructS{puba:u8}");
        for attr in [
            "bogus = 1",
            "layout = fast",
            "docs = maybe",
            "announce = 1",
            "meta = 1",
            "my_lib::check x",
            "docs = true, docs = false",
            "emit_item = true, bogus = 1",
        ] {
            let out = norm(&announce(ts(attr), item.clone()));
            assert!(
                out.starts_with("::core::compile_error!")
                    && with_item(&out)
                    && announced(&out)
                    && !out.ends_with("pubstructS{puba:u8}"),
                "{}: {}",
                attr,
                out
            );
        }
        // The options that were read are in the announcement; the others are not.
        let out = norm(&announce(ts("layout = single, docs = maybe"), item.clone()));
        assert!(
            out.contains("layout=single") && !out.contains("docs="),
            "{}",
            out
        );
        // The renamed option is an error too, and the announcement takes it for `announce`.
        for (attr, crate_name) in [
            ("crate = ::a", "::a"),
            ("crate = crate::spy, bogus = 1", "crate::spy"),
            ("crate = ::a, announce = ::b", "::b"),
            ("announce = ::b, crate = ::a", "::b"),
        ] {
            let out = norm(&announce(ts(attr), item.clone()));
            assert!(
                out.contains("isrenamed") && announced(&out),
                "{}: {}",
                attr,
                out
            );
            let capture = format!("#[derive({}::__private::Capture)]", crate_name);
            assert!(out.contains(&capture), "{}: {}", attr, out);
        }
        // `crate = ..` with no path in it is an error, and the default path is used.
        let out = norm(&announce(ts("crate = 1"), item.clone()));
        assert!(
            out.contains("isrenamed") && out.contains("#[derive(::announce::__private::Capture)]"),
            "{}",
            out
        );
        // With another attribute on the item: the runner is there, after the errors.
        let out = norm(&announce(
            ts("bogus = 1, layout = single"),
            ts("#[x] pub struct S { pub a: u8 }"),
        ));
        assert!(
            out.starts_with("::core::compile_error!")
                && out.contains("#[::announce::__private::__announce_runner(")
                && out.contains("layout=single"),
            "{}",
            out
        );
        // With no error there is nothing in front of the announcement.
        let out = norm(&announce(ts("layout = single"), item));
        assert!(!out.contains("compile_error") && announced(&out), "{}", out);
    }

    #[test]
    fn an_error_in_mock_emit_item_repeater_macro_name_or_a_reserved_name_is_not_recovered() {
        let item = ts("pub struct S { pub a: u8 }");
        // The item as written after the error, as before, and not announced.
        for attr in [
            "repeater = ::other::__repeater",
            "repeater = 1",
            "repeater = crate::A, repeater = crate::B",
            "macro_name = 1",
            "macro_name = A, macro_name = B",
            "emit_item = maybe",
            "mock",
            "meta = mock(x), docs = true",
            "my_lib::check, type_leak, bogus = 1",
        ] {
            let out = norm(&announce(ts(attr), item.clone()));
            assert!(
                out.starts_with("::core::compile_error!")
                    && out.ends_with("pubstructS{puba:u8}")
                    && !announced(&out),
                "{}: {}",
                attr,
                out
            );
        }
        // A mock, or no emitted item, drops the item: the errors only. Nothing is announced.
        for attr in [
            "mock = 1",
            "mock = a::A, mock = a::B",
            "emit_item = false, emit_item = true, docs = true",
            "emit_item = false, repeater = ::other::R",
        ] {
            let out = norm(&announce(ts(attr), item.clone()));
            assert!(
                out.contains("compile_error") && !out.contains("pubstructS") && !announced(&out),
                "{}: {}",
                attr,
                out
            );
        }
        // A mock, or `emit_item = false`, that is right is announced, and the item is not emitted.
        for attr in ["mock = x::Y, bogus = 1", "bogus = 1, emit_item = false"] {
            let out = norm(&announce(ts(attr), item.clone()));
            assert!(
                out.starts_with("::core::compile_error!")
                    && announced(&out)
                    && !out.contains("}pubstructS"),
                "{}: {}",
                attr,
                out
            );
        }
        // `emit_item = true` is not a drop.
        let out = norm(&announce(
            ts("emit_item = true, repeater = 1"),
            item.clone(),
        ));
        assert!(
            out.ends_with("pubstructS{puba:u8}") && !announced(&out),
            "{}",
            out
        );
        // An item that `#[announce]` does not take is not emitted (`mod m;` would look for a file),
        // and is not announced, with an error in the options or none.
        for item in ["fn f() {}", "mod m;"] {
            let out = norm(&announce(ts(""), ts(item)));
            assert!(out.starts_with("::core::compile_error!"), "{}", out);
            assert!(out.ends_with("\"}"), "{}", out);
            for attr in ["bogus = 1", "crate = ::a", "repeater = 1"] {
                let out = norm(&announce(ts(attr), ts(item)));
                assert!(
                    out.starts_with("::core::compile_error!")
                        && out.ends_with("\"}")
                        && out.matches("compile_error").count() == 1
                        && out.contains("announce:")
                        && !announced(&out),
                    "{}: {}",
                    attr,
                    out
                );
            }
        }
    }

    #[test]
    fn with_checks_the_attribute_sends_one_query_with_the_item_as_written() {
        let item = ts(
            "/// docs\n #[cfg(a)] #[derive(Debug)] pub struct S { #[my_lib] #[cfg(b)] pub a: u8 }",
        );
        let out = norm(&announce(
            ts("announce = ::l::announce, c(1), d::c(2)"),
            item,
        ));
        // Only the call of the first check: the list has the checks in order and ends with
        // `finish!`, the entry has the item as written (nothing evaluated, expanded or removed),
        // and the options in REST have the arguments of the checks.
        assert!(
            out.starts_with("c!{@announce_format\"2\"[c!,d::c!,::l::announce::__private::finish!]S!=>[]{#[doc=\"docs\"]#[cfg(a)]#[derive(Debug)]pubstructS{#[my_lib]#[cfg(b)]puba:u8}}{["),
            "{}",
            out
        );
        assert!(
            out.ends_with("u64;attr(announce=::l::announce,c(1),d::c(2))]}}"),
            "{}",
            out
        );
        assert_eq!(out.matches("c!{").count(), 1, "{}", out);
    }

    #[test]
    fn try_announce_returns_the_error_of_the_options() {
        let item = ts("pub struct S { pub a: u8 }");
        for attr in ["bogus = 1", "crate = ::a", "layout = fast", "mock = 1"] {
            assert!(try_announce(ts(attr), item.clone()).is_err(), "{}", attr);
        }
        assert!(try_announce(ts("layout = single"), item).is_ok());
    }
    use template_quote::ToTokens;

    #[test]
    fn define_repeater_is_type_leaks_definition() {
        let probe: TokenStream = module_probe_items()
            .iter()
            .map(|item| item.to_token_stream())
            .collect();
        for path in [
            "crate::__repeater",
            "crate::detail::__repeater",
            "crate::a::b::__my_repeater",
        ] {
            let out = try_define_repeater(ts(path)).unwrap();
            let parsed = syn::parse_str::<syn::Path>(path).unwrap();
            let def = DigitRepeater::new(parsed, REPEATER_TRAITS)
                .define()
                .unwrap();
            let expected = norm(&def.to_token_stream());
            let expected = format!("{}{}}}", expected.strip_suffix('}').unwrap(), norm(&probe));
            let got = norm(&out);
            assert_eq!(got, expected);
            // Hidden from the docs, so `missing_docs` skips its traits.
            let name = path.rsplit("::").next().unwrap();
            assert!(
                got.starts_with(&format!("#[doc(hidden)]pubmod{}{{", name)),
                "{}",
                got
            );
            assert!(got.contains("pubtraitRepeater16<"), "{}", got);
            assert!(!got.contains("Repeater17"), "{}", got);
        }
    }

    #[test]
    fn the_repeater_has_the_hidden_items_of_the_context_check() {
        let out = norm(&define_repeater(ts("crate::__repeater")));
        for item in [
            "pubstruct__AnnounceProbe<constID:u64>;",
            "pubstruct__AnnounceModule<constHASH:u64>;",
            "pubconstfn__announce_module_hash(path:&str)->u64{",
            "pubuse::core::module_pathas__announce_module_path;",
        ] {
            let at = out
                .find(item)
                .unwrap_or_else(|| panic!("{} in {}", item, out));
            assert!(out[..at].ends_with("#[doc(hidden)]"), "{}", item);
        }
    }

    #[test]
    fn layout_is_an_option_of_the_attribute() {
        let item = "pub struct S { pub a: u8 }";
        let captured = |opts: &str| {
            norm(
                &capture(derive_input(
                    &format!("7u64; announce = ::l::announce{}", opts),
                    item,
                ))
                .unwrap(),
            )
        };
        assert!(!captured("").contains("__announce_emit"));
        assert!(!captured(", layout = direct").contains("__announce_emit"));
        assert!(captured(", layout = single").contains("__announce_emit"));
        let out = norm(&announce(ts("layout = single"), ts(item)));
        assert!(out.contains("#[__announce("), "{}", out);
        assert!(out.contains("layout=single"), "{}", out);
        let out = norm(&announce(
            ts("layout = single"),
            ts(&format!("#[x] {}", item)),
        ));
        assert!(
            out.contains(
                "__announce_runner(__announce_format_version=\"2\",__announce_sentinel=\"impl\",layout=single)"
            ),
            "{}",
            out
        );
    }

    #[test]
    fn the_attribute_reads_no_more_than_the_head_of_the_item() {
        // The derive validates the rest: an item with a syntax error is passed on.
        for item in ["pub struct S { pub a: }", "pub trait T { fn }"] {
            let out = norm(&announce(TokenStream::new(), ts(item)));
            assert!(
                (out.contains("Capture") || out.contains("__announce_runner"))
                    && !out.contains("compile_error"),
                "{}",
                out
            );
        }
    }
}
