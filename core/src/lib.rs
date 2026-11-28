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
use proc_macro2::{TokenStream, TokenTree};
use template_quote::{quote, ToTokens};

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
/// trampoline holds, and the checks get, has its `#[doc = ..]` attributes
/// removed unless `docs = true`; the emitted item keeps them.
///
/// With checks (`my_lib::check`) the result is not the item yet: it is the
/// call of the first check, with the query that asks every check which
/// attributes it owns. The last element of the query is the hidden macro
/// `finish!` of the `announce` crate (`<crate path>::__private::finish!`), which expands to
/// what is described above. The item in the query has the parentheses that the groups of the
/// fragments of a `macro_rules!` stand for (`&'static (dyn A + B)`), as the checks cannot pass
/// the groups on. See the [`check`] module for the protocol.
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
/// On an error in the options, the item is emitted after the `compile_error!`, so that its uses
/// compile and the error is the only one. With `mock = ..` or `emit_item = false` it is not, as
/// then the item is never emitted. An item that `#[announce]` does not take is not emitted either.
pub fn announce(attr: TokenStream, item: TokenStream) -> TokenStream {
    let keep = !drops_item(&attr);
    try_announce(attr, item.clone()).unwrap_or_else(|e| {
        let mut out = e.to_compile_error();
        // The options and the kind of the item are all that can fail: when the item is one that
        // `#[announce]` takes, the error is one of the options.
        if keep && scan::head(&item).is_ok() {
            out.extend([item]);
        }
        out
    })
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
/// The item is not parsed here: only its kind and name are read (`scan`), to
/// refuse what is not supported at once. Its syntax is validated once, by the parse of
/// the `Capture` derive that the runner (or this attribute, when it announces at once)
/// emits.
pub fn try_announce(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let mut t = timing::Timer::new("attribute");
    let opts: Options = syn::parse2(attr)?;
    t.step("options");
    let head = scan::head(&item)?;
    t.subject(|| format!("{:?} {}", head.kind, head.ident));
    t.step("scan");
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
/// writes it (`type_leak::repeater_definition`).
///
/// ```
/// let out = announce_core::define_repeater("crate::__repeater".parse().unwrap());
/// let out = out.to_string();
/// assert!(out.contains("pub mod __repeater"), "{}", out);
/// assert!(out.contains("macro_rules ! __repeater_proj"), "{}", out);
/// ```
///
/// `$path` is the path of the module in the crate that expands the macro: `crate::__repeater`, or
/// `crate::detail::__repeater` where the macro is in `pub mod detail`. `$crate::..` is accepted
/// too, for a `macro_rules!` that calls it. The path must be the module where the macro is
/// called: the macro of the module reaches the traits by that path, and a copy in another crate
/// calls it. A wrong path is a compile error at the call: the module ends with a check of the path,
/// and a path that cannot name the module (a leading `::`, a first name other than `crate` or
/// `$crate`, no name after `crate`, arguments) is an error at the path. A path to nothing is an
/// error at the path, and the path of another repeater module is a mismatch of types.
///
/// The module is always `pub`. Its traits, its macro and the check, and what they need from the
/// crate that expands it, are in the docs of [`type_leak::repeater_definition`]. It also has a few
/// hidden items for the check of `Entry::same_context_check` (`format::Entry`): a probe, the type
/// of a module, the hash of a module path and `module_path!`. An error in the input comes back as
/// a `compile_error!` invocation; see [`try_define_repeater`] for a [`syn::Error`].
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
    let mut definition = type_leak::repeater_definition(&path)?;
    definition.attrs.push(syn::parse_quote! {
        #[doc = "The repeater of `#[announce(repeater = ..)]`: a module that carries the types \
                 of announced items, which do not resolve in other crates, to the macros that \
                 copy them. Defined by `announce::define_repeater!`; do not implement its traits \
                 or write its paths yourself."]
    });
    // type-leak's check of the path names its traits by the path as written, so a crate that denies
    // `unused_qualifications` would get an error at the call.
    definition
        .attrs
        .push(syn::parse_quote! { #[allow(unused_qualifications)] });
    // The traits and their `type Type` have no docs, and a crate that denies `missing_docs` would
    // need a wrapper module around the call.
    definition
        .attrs
        .push(syn::parse_quote! { #[allow(missing_docs)] });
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
    use crate::test_util::{derive_input, finish_input, norm, ts, CHK};

    #[test]
    fn an_error_keeps_the_item_unless_it_is_not_emitted() {
        let item = ts("pub struct S { pub a: u8 }");
        let out = norm(&announce(ts("bogus = 1"), item.clone()));
        assert!(
            out.contains("compile_error") && out.ends_with("pubstructS{puba:u8}"),
            "{}",
            out
        );
        // The renamed option is an error too, and keeps the item.
        let out = norm(&announce(ts("crate = ::a"), item.clone()));
        assert!(
            out.contains("isrenamed") && out.ends_with("pubstructS{puba:u8}"),
            "{}",
            out
        );
        for attr in ["mock = x::Y, bogus = 1", "bogus = 1, emit_item = false"] {
            let out = norm(&announce(ts(attr), item.clone()));
            assert!(
                out.contains("compile_error") && !out.contains("pubstructS"),
                "{}",
                out
            );
        }
        // `emit_item = true` emits it.
        let out = norm(&announce(ts("emit_item = true, bogus = 1"), item));
        assert!(out.ends_with("pubstructS{puba:u8}"), "{}", out);
        // An item that `#[announce]` does not take is not emitted (`mod m;` would look for a file).
        for item in ["fn f() {}", "mod m;"] {
            let out = norm(&announce(ts(""), ts(item)));
            assert!(out.starts_with("::core::compile_error!"), "{}", out);
            assert!(out.ends_with("\"}"), "{}", out);
        }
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
            let def = type_leak::repeater_definition(&parsed).unwrap();
            let expected = norm(&def.to_token_stream());
            let expected = format!("{}{}}}", expected.strip_suffix('}').unwrap(), norm(&probe));
            let got = norm(&out);
            assert!(got.ends_with(&expected), "{}\n{}", got, expected);
            assert!(got.starts_with("#[doc="), "{}", got);
            let name = path.rsplit("::").next().unwrap();
            assert!(got.contains(&format!("pubmod{}{{", name)), "{}", got);
            assert!(
                got.contains(&format!("#[allow(missing_docs)]pubmod{}{{", name)),
                "{}",
                got
            );
            assert_eq!(got.matches("missing_docs").count(), 1, "{}", got);
            // type-leak's check names the module by the path as written, so no wrapper is needed.
            assert!(
                got.contains(&format!(
                    "#[allow(unused_qualifications)]#[allow(missing_docs)]pubmod{}{{",
                    name
                )),
                "{}",
                got
            );
            assert!(
                got.contains(&format!("macro_rules!{}_proj", name)),
                "{}",
                got
            );
        }
    }

    #[test]
    fn the_check_that_the_path_is_the_module_is_type_leaks_and_in_the_module() {
        for (path, name) in [
            ("crate::__repeater", "__repeater"),
            ("crate::detail::__repeater", "__repeater"),
            ("crate::a::b::__my_repeater", "__my_repeater"),
        ] {
            let got = norm(&define_repeater(ts(path)));
            let module = got.find(&format!("pubmod{}{{", name)).unwrap();
            let check = got
                .find("const_:()={")
                .unwrap_or_else(|| panic!("no check in {}", got));
            let probe = got.find("pubstruct__AnnounceProbe").unwrap();
            assert!(module < check && check < probe, "{}", got);
            assert_eq!(got.matches("__type_leak_is_here").count(), 1, "{}", got);
            assert!(got.ends_with('}'), "{}", got);
            assert!(!got.contains("__announce_repeater_is_here"), "{}", got);
        }
    }

    #[test]
    fn a_path_that_cannot_name_the_module_is_type_leaks_error_at_the_path() {
        for (bad, text) in [
            ("::crate::__repeater", "has no leading `::`"),
            ("other::__repeater", "starts with `crate` or `$crate`"),
            ("self::__repeater", "starts with `crate` or `$crate`"),
            ("Repeater", "starts with `crate` or `$crate`"),
            ("crate", "ends with the name of the module"),
        ] {
            let error = try_define_repeater(ts(bad)).unwrap_err().to_string();
            assert!(
                error.starts_with("the path of the Repeater module ") && error.contains(text),
                "{}: {}",
                bad,
                error
            );
            let out = norm(&define_repeater(ts(bad)));
            assert!(
                out.starts_with("::core::compile_error!") && !out.contains("pubmod"),
                "{}",
                out
            );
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
    fn define_repeater_reports_a_bad_input() {
        for bad in [
            "",
            "crate",
            "__repeater",
            "::crate::__repeater",
            "other::__repeater",
            "self::__repeater",
            "crate::__repeater extra",
            "crate::__repeater<u8>",
            "crate::m<u8>::__repeater",
            "crate::__repeater, crate::other",
            "1",
            "pub Repeater",
            "pub(crate) Repeater",
            "Repeater",
        ] {
            let e = try_define_repeater(ts(bad)).err();
            assert!(e.is_some(), "{:?} was accepted", bad);
        }
        let out = norm(&define_repeater(ts("pub Repeater")));
        assert!(
            out.starts_with("::core::compile_error!")
                && out.contains("expected`define_repeater!(<path>)`")
                && out.contains("define_repeater!(crate::__repeater)")
                && out.contains("define_repeater!(pubRepeater)"),
            "{}",
            out
        );
    }

    #[test]
    fn announce_names_the_given_crate() {
        for item in ["pub struct S { pub a: u8 }", "pub trait T { fn f(&self); }"] {
            let out = norm(&announce(ts("announce = ::l::announce"), ts(item)));
            assert!(out.starts_with(&norm(&ts(item))), "{}", out);
            assert!(
                out.contains("derive(::l::announce::__private::Capture)"),
                "{}",
                out
            );
            assert!(
                out.contains("#[::l::announce::__private::remove]"),
                "{}",
                out
            );
            assert!(!out.contains("__announce_runner"), "{}", out);
        }
        let out = norm(&announce(
            ts("announce = ::l::announce"),
            ts("#[derive(Debug)] pub struct S { pub a: u8 }"),
        ));
        assert_eq!(
            out,
            [
                "#[derive(Debug)]#[::l::announce::__private::__announce_runner(__announce_format_version=\"2\",__announce_sentinel=\"impl\",announce=::l::announce)]pubstructS{puba:u8}",
                CHK
            ]
            .concat()
        );
    }

    #[test]
    fn announce_through_options_equals_the_attribute() {
        let mut opts: Options = syn::parse2(ts("macro_name = N")).unwrap();
        opts.announce = Some(syn::parse_quote!(::l::announce));
        let item = ts("pub struct S;");
        let a = norm(&announce(opts.to_token_stream(), item.clone()));
        let b = norm(&announce(
            ts("announce = ::l::announce, macro_name = N"),
            item,
        ));
        // The random numbers differ, so compare the arguments only.
        let args = |s: &str| {
            s.split("u64;")
                .nth(1)
                .unwrap()
                .split(")]")
                .next()
                .unwrap()
                .to_string()
        };
        assert_eq!(args(&a), "announce=::l::announce,macro_name=N");
        assert_eq!(args(&a), args(&b));
    }

    #[test]
    fn errors_are_compile_error_tokens_or_syn_errors() {
        let bad = ts("fn f() {}");
        let out = announce(TokenStream::new(), bad.clone());
        assert!(out.to_string().contains("compile_error"), "{}", out);
        let e = try_announce(TokenStream::new(), bad).err().unwrap();
        assert!(e.to_string().contains("supports struct, enum"), "{}", e);
        let e = try_announce(ts("nope = 1"), ts("struct S;")).err().unwrap();
        assert!(e.to_string().contains("unknown announce option"), "{}", e);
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
    fn checks_send_the_query_before_anything_is_emitted() {
        let out = norm(&announce(
            ts("announce = ::l::announce, a::check, b::check(x), meta = m::info"),
            ts("pub struct S { pub a: u8 }"),
        ));
        assert!(
            out.starts_with(
                "a::check!{@announce_format\"2\"[a::check!,b::check!,::l::announce::__private::finish!]S!=>[]{pubstructS{puba:u8}}{[",
            ),
            "{}",
            out
        );
        assert!(
            out.contains(";attr(announce=::l::announce,meta=m::info,a::check,b::check(x))]}}"),
            "{}",
            out
        );
        assert!(
            !out.contains("Capture")
                && !out.contains("__announce_runner")
                && out.matches("pubstructS").count() == 1,
            "{}",
            out
        );
        let out = norm(&announce(
            ts("announce = ::l::announce, meta = m::info"),
            ts("pub struct S;"),
        ));
        assert!(
            !out.contains("finish!") && out.contains("Capture"),
            "{}",
            out
        );
    }

    /// `pub type N = (&'static «dyn A + B», [u8; «1 + 2» * 3]);` as a `macro_rules!` makes it
    /// (the groups without delimiters are between `«` and `»`), after the attributes `attrs`.
    fn item_with_fragments(attrs: &str) -> TokenStream {
        use proc_macro2::{Delimiter, Group, TokenTree};
        let fragment = |tokens: &str| TokenTree::Group(Group::new(Delimiter::None, ts(tokens)));
        let mut tuple = ts("&'static");
        tuple.extend([fragment("dyn A + B")]);
        let mut array = ts("u8;");
        array.extend([fragment("1 + 2")]);
        array.extend(ts("* 3"));
        tuple.extend(ts(","));
        tuple.extend([TokenTree::Group(Group::new(Delimiter::Bracket, array))]);
        let mut item = ts(&format!("{} pub type N =", attrs));
        item.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, tuple))]);
        item.extend(ts(";"));
        item
    }

    fn has_invisible_group(t: &TokenStream) -> bool {
        use proc_macro2::{Delimiter, TokenTree};
        t.clone().into_iter().any(|t| match t {
            TokenTree::Group(g) => {
                g.delimiter() == Delimiter::None || has_invisible_group(&g.stream())
            }
            _ => false,
        })
    }

    #[test]
    fn the_query_carries_the_item_with_the_parentheses_of_its_fragments() {
        // The checks forward the query's tokens and lose groups without delimiters, so the
        // parentheses they stand for are made before the query is sent, with or without
        // attributes that can expand.
        for attrs in ["", "#[x]", "#[x] #[y]"] {
            let item = item_with_fragments(attrs);
            let out = announce(ts("announce = ::l::announce, a::check"), item.clone());
            assert!(!has_invisible_group(&out), "{}", out);
            let out = norm(&out);
            assert!(
                out.contains(&format!(
                    "N!=>[]{{{}pubtypeN=(&'static(dynA+B),[u8;(1+2)*3]);}}{{[",
                    attrs.replace(' ', "")
                )),
                "{}",
                out
            );
            // Without checks the groups stay.
            let out = announce(ts("announce = ::l::announce"), item);
            assert!(has_invisible_group(&out), "{}", out);
        }
        // A group that needs no parentheses stays as it is.
        use proc_macro2::{Delimiter, Group, TokenTree};
        let mut fields = ts("pub a:");
        fields.extend([TokenTree::Group(Group::new(Delimiter::None, ts("u8")))]);
        let mut item = ts("pub struct S");
        item.extend([TokenTree::Group(Group::new(Delimiter::Brace, fields))]);
        let out = announce(ts("announce = ::l::announce, a::check"), item);
        assert!(has_invisible_group(&out), "{}", out);
    }

    // ---- several announcements of one item (see `runner`) --------------------------

    /// Follows `#[announce(..)]` on the item the way rustc does, with checks that own attributes
    /// (`owned`: the check and the names it owns), until the trampoline: the first attribute whose
    /// path ends in `announce` is expanded, then the runner; the other attributes are inert here.
    /// Returns the terminal output and how many times the query was sent.
    fn drive(attr: &str, item: &str, owned: &[(&str, &[&str])]) -> (String, usize) {
        let (mut attr, mut item) = (ts(attr), ts(item));
        let mut queries = 0;
        let mut out = announce(attr.clone(), item.clone());
        for _ in 0..20 {
            let query = syn::parse2::<syn::Macro>(out.clone())
                .ok()
                .and_then(|m| syn::parse2::<format::Input>(m.tokens).ok())
                .filter(|input| input.is_attrs_query());
            if let Some(q) = query {
                // Play the checks: each adds its `attrs(..)`, `finish!` ends the query.
                queries += 1;
                let mut names = OwnedAttrs::new();
                for c in &q.list.0 {
                    let text: String = norm(&c.to_token_stream()).replace('!', "");
                    for (check, own) in owned {
                        if *check == text {
                            names.extend(OwnedAttrs::from_strs(own).names().iter().cloned());
                        }
                    }
                }
                let mut entry = q.entries[0].clone();
                if !names.is_empty() {
                    entry.meta.push(syn::parse2(quote! { #names }).unwrap());
                }
                let (last, rest) = (q.list.0.last().unwrap(), &q.rest);
                out = finish(quote! { [ #last ] #entry #rest });
                continue;
            }
            if norm(&out).contains("Capture") {
                return (norm(&out), queries);
            }
            let o = scan::outer(&out);
            let at = o
                .attrs
                .iter()
                .position(|a| a.segments.last().map_or(false, |l| l == "announce"))
                .or_else(|| {
                    o.attrs.iter().position(|a| {
                        a.segments
                            .last()
                            .map_or(false, |l| l == "__announce_runner")
                    })
                })
                .unwrap_or_else(|| panic!("nothing left to expand: {}", norm(&out)));
            attr = o.attrs[at].args.clone().unwrap().stream();
            item = o
                .tts
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != o.attrs[at].at && *i != o.attrs[at].at + 1)
                .map(|(_, t)| t.clone())
                .collect();
            let is_runner = o.attrs[at]
                .segments
                .last()
                .map_or(false, |l| l == "__announce_runner");
            out = if is_runner {
                run_announce(attr.clone(), item.clone())
            } else {
                announce(attr.clone(), item.clone())
            };
        }
        panic!("no end: {}", norm(&out));
    }

    #[test]
    fn the_query_is_sent_once_for_an_announcement() {
        let owned: &[(&str, &[&str])] = &[("a::check", &["my_lib"]), ("b::check", &["other"])];
        let first = norm(&announce(
            ts("announce = ::l::announce, a::check"),
            ts("#[other] #[my_lib(x)] pub struct S;"),
        ));
        assert!(
            first.starts_with("a::check!{@announce_format\"2\"[a::check!,"),
            "{}",
            first
        );
        let runner = norm(&finish(finish_input(
            "announce=::l::announce,a::check",
            "#[other] #[my_lib(x)] pub struct S;",
            "attrs(my_lib)",
        )));
        assert_eq!(
            runner,
            [
                "#[other]#[::l::announce::__private::__announce_runner(__announce_format_version=\"2\",__announce_sentinel=\"impl\",__announce_owned(my_lib),announce=::l::announce,a::check)]#[my_lib(x)]pubstructS;",
                CHK
            ]
            .concat()
        );
        let (end, queries) = drive(
            "announce = ::l::announce, a::check",
            "#[other] #[my_lib(x)] pub struct S;",
            owned,
        );
        assert_eq!(queries, 1, "{}", end);
        assert_eq!(end.matches("Capture").count(), 1, "{}", end);
        assert!(
            end.contains("#[__announce(")
                && end.contains("[my_lib];announce=::l::announce,a::check)]"),
            "{}",
            end
        );
        let (end, queries) = drive(
            "announce = ::l::announce, b::check",
            "#[x] pub struct S;",
            &[],
        );
        assert_eq!(queries, 1, "{}", end);
        let (end, queries) = drive("announce = ::l::announce, a::check", "pub struct S;", owned);
        assert_eq!(queries, 1);
        assert!(!end.contains("__announce_runner"), "{}", end);
    }

    #[test]
    fn two_announcements_with_checks_ask_once_each() {
        // Merged into the runner: one query for each announcement, and the answers are united.
        let owned: &[(&str, &[&str])] = &[("a::check", &["my_lib"]), ("b::check", &["other"])];
        let item = "#[::l::announce::announce(b::check)] #[my_lib(x)] #[other(y)] pub struct S;";
        let (end, queries) = drive("announce = ::l::announce, a::check", item, owned);
        assert_eq!(queries, 2, "{}", end);
        assert_eq!(end.matches("Capture").count(), 1, "{}", end);
        assert!(
            end.contains("[my_lib,other];announce=::l::announce,a::check,b::check)]"),
            "{}",
            end
        );
        let item = "#[::l::announce::announce(a::check)] #[my_lib(x)] pub struct S;";
        let (end, queries) = drive("announce = ::l::announce, a::check", item, owned);
        assert_eq!(queries, 2, "{}", end);
        assert_eq!(end.matches("a::check").count(), 1, "{}", end);
        let item = "#[::l::announce::announce(b::check)] #[my_lib(x)] #[other(y)] pub trait T {}";
        let (end, queries) = drive("announce = ::l::announce, a::check", item, owned);
        assert_eq!(queries, 2, "{}", end);
        assert!(end.contains("[my_lib,other];"), "{}", end);
    }

    #[test]
    fn an_item_that_is_not_emitted_goes_through_the_runner_as_well() {
        for opt in ["emit_item = false", "mock = a::B"] {
            let attr = format!("announce = ::l::announce, {}", opt);
            // A `mock` cannot have a derive (see `runner`).
            let other = if opt == "mock = a::B" {
                "#[x::other]"
            } else {
                "#[derive(Debug)]"
            };
            let item = format!("{} pub struct S;", other);
            let out = norm(&announce(ts(&attr), ts(&item)));
            // The item is not emitted, so the sentinel is the call of the trampoline.
            let want = format!(
                "{}#[::l::announce::__private::__announce_runner(__announce_format_version=\"2\",__announce_sentinel=\"macro\",announce=::l::announce,{})]pubstructS;S!{{@announce_format\"2\"@__announce_exists}}",
                norm(&ts(other)),
                opt.replace(' ', "")
            );
            assert_eq!(out, want);
            let out = norm(&announce(ts(&attr), ts("pub struct S;")));
            assert!(
                out.starts_with("#[derive(::l::announce::__private::Capture)]")
                    && !out.contains("__announce_runner"),
                "{}",
                out
            );
            assert_eq!(out.matches("pubstructS").count(), 1, "{}", out);
            let args = format!("__announce_format_version = \"2\", {}", attr);
            let out = norm(&run_announce(ts(&args), ts("#[doc = \"d\"] pub struct S;")));
            assert!(
                out.starts_with("#[derive(::l::announce::__private::Capture)]"),
                "{}",
                out
            );
            assert_eq!(out.matches("pubstructS").count(), 1, "{}", out);
            let out = norm(&announce(ts(&format!("{}, a::check", attr)), ts(&item)));
            assert!(
                out.starts_with("a::check!{@announce_format\"2\"[a::check!,"),
                "{}",
                out
            );
            let end = norm(&finish(finish_input(
                &format!("announce=::l::announce,{},a::check", opt.replace(' ', "")),
                &item,
                "attrs(my_lib)",
            )));
            assert!(
                end.contains("pubstructS;S!{@announce_format\"2\"@__announce_exists}")
                    && end.contains("__announce_runner(__announce_format_version=\"2\",__announce_sentinel=\"macro\",__announce_owned(my_lib),"),
                "{}",
                end
            );
        }
    }

    #[test]
    fn announcements_merge_with_one_that_is_not_emitted() {
        // A set value wins over an unset one, in both orders. `emit_item` is false if any
        // announcement says so.
        let runner = |opt: &str| {
            format!(
                "#[::l::announce::__private::__announce_runner(__announce_format_version = \"2\"{})]",
                opt
            )
        };
        let out = norm(&announce(
            ts("meta = a::x"),
            ts(&format!(
                "#[x] {} pub struct S;",
                runner(", emit_item = false")
            )),
        ));
        assert!(out.contains("emit_item=false,meta=a::x)]"), "{}", out);
        let out = norm(&announce(
            ts("emit_item = false"),
            ts(&format!("#[x] {} pub struct S;", runner(", meta = a::x"))),
        ));
        assert!(out.contains("emit_item=false"), "{}", out);
        assert!(out.contains("meta=a::x"), "{}", out);
        let out = norm(&announce(
            ts("mock = a::B"),
            ts(&format!(
                "#[x] {} pub trait S {{}}",
                runner(", meta = a::x")
            )),
        ));
        assert!(
            out.contains("mock=a::B") && !out.contains("compile_error"),
            "{}",
            out
        );
        // `true` is the default, so it never conflicts with `false`.
        for (me, other) in [
            ("emit_item = false", ", emit_item = true"),
            ("emit_item = true", ", emit_item = false"),
        ] {
            let out = norm(&announce(
                ts(me),
                ts(&format!("#[x] {} pub trait S {{}}", runner(other))),
            ));
            assert!(
                out.contains("emit_item=false") && !out.contains("compile_error"),
                "{} {}: {}",
                me,
                other,
                out
            );
        }
        let out = norm(&announce(
            ts("mock = a::B"),
            ts(&format!(
                "#[x] {} pub trait S {{}}",
                runner(", mock = a::C")
            )),
        ));
        assert!(
            out.starts_with("::core::compile_error!") && out.contains("mock="),
            "{}",
            out
        );
    }

    #[test]
    fn announcements_merge_only_under_one_trampoline_name() {
        let runner = |opts: &str| {
            format!(
                "#[::l::announce::__private::__announce_runner(__announce_format_version = \"2\"{})]",
                opts
            )
        };
        // Unset is the name of the item: `Parse!` and `ParseAlt!` are two names.
        let item = format!("#[x] {} pub trait Parse {{}}", runner(""));
        let out = norm(&announce(ts("macro_name = ParseAlt"), ts(&item)));
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        assert_eq!(out.matches("compile_error").count(), 1, "{}", out);
        assert!(out.contains("(`ParseAlt`and`Parse`)"), "{}", out);
        assert!(out.contains("onetrampoline"), "{}", out);
        assert!(out.ends_with(&norm(&ts(&item))), "{}", out);
        let out = norm(&run_announce(
            ts("__announce_format_version = \"2\", macro_name = ParseAlt"),
            ts(&format!("{} pub trait Parse {{}}", runner(""))),
        ));
        assert!(out.starts_with("::core::compile_error!"), "{}", out);
        assert!(out.contains("(`ParseAlt`and`Parse`)"), "{}", out);
        // The same name, set in one of them or in both, is one trampoline.
        for (attr, set) in [
            ("macro_name = Parse", ""),
            ("", ", macro_name = Parse"),
            ("macro_name = ParseAlt", ", macro_name = ParseAlt"),
        ] {
            let item = format!("#[x] {} pub trait Parse {{}}", runner(set));
            let out = norm(&announce(ts(attr), ts(&item)));
            assert!(!out.contains("compile_error"), "{}: {}", item, out);
            assert_eq!(out.matches("__announce_runner").count(), 1, "{}", out);
        }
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
        for (src, msg) in [
            ("pub fn f() {}", "supports struct, enum"),
            ("mod m;", "only inline modules"),
            ("impl S {}", "supports struct, enum"),
        ] {
            let e = try_announce(TokenStream::new(), ts(src)).err().unwrap();
            assert!(e.to_string().contains(msg), "{}: {}", src, e);
        }
        for src in [
            "struct S;",
            "pub(crate) enum E {}",
            "union U { a: u8 }",
            "pub unsafe trait T {}",
            "type A = u8;",
            "mod m { }",
        ] {
            assert!(try_announce(TokenStream::new(), ts(src)).is_ok(), "{}", src);
        }
    }
}
