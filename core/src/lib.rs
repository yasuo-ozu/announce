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
    use crate::test_util::{derive_input, norm, ts};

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
