//! The arms of the trampoline, the `macro_rules!` that holds the item, in both layouts.

use super::{apply, Pass};
use crate::format::OwnedAttrs;
use crate::options::{Layout, Options};
use crate::timing::Timer;
use crate::tokens::hex;
use proc_macro2::{Ident, Span, TokenStream};
use syn::Visibility;
use template_quote::quote;

/// What the generated macro passes on: the (escaped) META and the (escaped) payload.
pub(crate) struct Variant {
    pub(crate) meta: TokenStream,
    pub(crate) payload: TokenStream,
    /// The payload or the META contains `$`, escaped as `$__dollar`. The arm that emits them
    /// binds the real `$` then (the META is emitted by the arm that holds the payload).
    pub(crate) needs_dollar: bool,
}

/// Tokens (delimiters of a group counted) from which `layout = auto` holds the
/// item once (`Layout::Single`) instead of copying it into each arm
/// (`Layout::Direct`), counted on the escaped payload plus META.
///
/// Chosen by measurement: a direct trampoline copies
/// the item into three arms and takes one expansion; a single-copy one holds it
/// once and takes three expansions (two through the derive route). The single
/// copy has the smaller `.rmeta` from about 90 tokens; 300 weighs that against
/// the expansions, which cost time and recursion depth on the calling side.
pub(crate) const SINGLE_COPY_THRESHOLD: usize = 300;

/// Whether the trampoline of an item of `size` tokens (payload and META) holds
/// the item once.
pub(crate) fn is_single(layout: Layout, size: usize) -> bool {
    match layout {
        Layout::Single => true,
        Layout::Direct => false,
        Layout::Auto => size > SINGLE_COPY_THRESHOLD,
    }
}

/// One text for every malformed call, so that the macros of all definitions
/// share one string. Rustc's note names the macro.
const BAD_INPUT: &str =
    "announce: invalid trampoline input; expected `Item! { [Item!, next!, ..] .. }` \
     (a head and at least one continuation; a derive or attribute head goes through \
     `announce::format::redirect`) with an optional leading `@announce_format \"2\"`";

/// The derive/attribute route emits an item (the dummy enum): an error in
/// expression position (`(expr)`).
const DERIVE_IN_EXPR: &str =
    "announce: a derive/attribute continuation emits items, so it cannot be used with `(expr)`";

/// `$( ( $($__announce_o:tt)* ) )?`: the global options group.
fn opts_pat() -> TokenStream {
    quote! { $( ( $($__announce_o:tt)* ) )? }
}

fn opts_out() -> TokenStream {
    quote! { $( ( $($__announce_o)* ) )? }
}

/// `@announce_format "2"`: every call that a trampoline makes starts with it, to the
/// next element and to itself. The trampolines write it with the version of this
/// crate ([`ANNOUNCE_FORMAT`](crate::format::ANNOUNCE_FORMAT)); a pattern that reads
/// a call from outside takes it as optional ([`format_pat`]), because a call by
/// hand has none. A call with another version has an arm of its own ([`arms`]), whose
/// error names both versions, like the error of the parsers.
fn format_out() -> TokenStream {
    crate::format::format_prefix()
}

/// `$( @announce_format "2" )?`: what a pattern starts with that is called by a
/// helper (with the prefix) or by hand (without it).
fn format_pat() -> TokenStream {
    let format = format_out();
    quote! { $( #format )? }
}

/// The head of the list: `path::to::macro!`, or `#[attr] Name?`. One pattern
/// for both, with an optional group for each, instead of an arm for each
/// (rare) head shape.
fn head_pat() -> TokenStream {
    quote! { $( $($hp:ident)? $(:: $hs:ident)* ! )? $( #[$($ha:tt)*] $($hid:ident)? )? }
}

/// The head as the `KEY` of an entry.
fn head_key() -> TokenStream {
    quote! { $( $($hp)? $(:: $hs)* ! )? $( #[$($ha)*] $($hid)? )? }
}

/// The error for `(expr)` followed by a derive or attribute continuation.
/// `lead` is what the pattern starts with.
fn expr_error_arm(lead: &TokenStream) -> TokenStream {
    let head = head_pat();
    quote! {
        (#lead (expr $($__announce_eo:tt)*) [ #head , #[$($na:tt)*] $($tail:tt)* ] $($r:tt)*) => {
            compile_error! { #DERIVE_IN_EXPR }
        };
    }
}

/// The arms that pass an entry on, one for every next shape (a bang, a named
/// attribute, an anonymous attribute). `lead` is what
/// each pattern starts with, and `entry` is `KEY => [META] { ITEM }` for the
/// head `key`.
fn shape_arms(
    lead: &TokenStream,
    entry: &dyn Fn(&TokenStream) -> TokenStream,
    fallback: &Ident,
) -> TokenStream {
    let (opts_pat, opts_out) = (opts_pat(), opts_out());
    let (head, key) = (head_pat(), head_key());
    let (format, entry) = (format_out(), entry(&key));
    let bang = quote! {
        $($np)? $(:: $ns)* ! {
            #format
            #opts_out
            [ $($np)? $(:: $ns)* ! $($tail)* ]
            #entry
            $($r)*
        }
    };
    let named = quote! {
        #[$($na)*]
        #[allow(dead_code, non_camel_case_types)]
        enum $nid {
            __AnnouncePayload = (stringify! {
                #format
                #opts_out
                [ #[$($na)*] $nid $(, $($tail)*)? ]
                #entry
                $($r)*
            }, 0).1
        }
    };
    let anon = quote! {
        #[$($na)*]
        #[allow(dead_code, non_camel_case_types)]
        enum #fallback {
            __AnnouncePayload = (stringify! {
                #format
                #opts_out
                [ #[$($na)*] #fallback $($tail)* ]
                #entry
                $($r)*
            }, 0).1
        }
    };
    quote! {
        (#lead #opts_pat [ #head , $($np:ident)? $(:: $ns:ident)* ! $($tail:tt)* ] $($r:tt)*) => { #bang };
        (#lead #opts_pat [ #head , #[$($na:tt)*] $nid:ident $(, $($tail:tt)*)? ] $($r:tt)*) => { #named };
        (#lead #opts_pat [ #head , #[$($na:tt)*] $($tail:tt)* ] $($r:tt)*) => { #anon };
    }
}

/// `Layout::Direct`: every arm holds its own copy of the item.
///
/// A payload or META containing `$` is escaped as `$__dollar`, and the arms that pass
/// it on require a leading `@__announce_dollar { $ }`: `$__dollar:tt` binds a
/// real `$`, so substituting it un-escapes them in place. The caller
/// does not write the prefix: a bang-head call re-invokes the trampoline
/// once through its own path (the head) with the prefix added, and
/// `announce::format::redirect` adds it for the derive route. No helper items
/// are emitted, so the expansion is a single macro call in every position.
///
/// `redirect` writes `@__announce_self { path } @__announce_dollar { $ }`
/// before the list, for the layouts that call themselves again; the arms of
/// this layout ignore the self path. A payload
/// without `$` ignores the dollar prefix too. All of these come after the optional
/// `@announce_format "2"`, which is first in every call.
fn direct_arms(fallback: &Ident, v: &Variant) -> TokenStream {
    let Variant {
        meta,
        payload,
        needs_dollar,
    } = v;
    let (format_pat, format_out) = (format_pat(), format_out());
    let prefix = if *needs_dollar {
        quote! { #format_pat $( @__announce_self { $($__announce_s:tt)* } )? @__announce_dollar { $__dollar:tt } }
    } else {
        quote! { #format_pat $( @__announce_self { $($__announce_s:tt)* } @__announce_dollar { $__announce_d:tt } )? }
    };
    let mut out = expr_error_arm(&format_pat);
    out.extend(shape_arms(
        &prefix,
        &|key| quote! { #key => [ #meta ] { #payload } },
        fallback,
    ));
    if *needs_dollar {
        out.extend(quote! {
            (#format_pat $( ($($o:tt)*) )? [ $($hp:ident)? $(:: $hs:ident)* ! $($l:tt)* ] $($r:tt)*) => {
                $($hp)? $(:: $hs)* ! { #format_out @__announce_dollar { $ } $( ($($o)*) )? [ $($hp)? $(:: $hs)* ! $($l)* ] $($r)* }
            };
        });
    }
    out
}

/// `Layout::Single`: the item is in one arm, and the routing and output arms
/// carry none.
///
/// 1. A call `($(opts)? [head! ..] REST)` has its head's path re-invoked with
///    `@__announce_self { head path } @__announce_dollar { $ }` before it
///    (the derive route's `redirect` writes the same prefix).
/// 2. The only arm that holds the item binds that prefix and calls the
///    trampoline again through the path it names, with
///    `@__announce_emit [META] { ITEM }` in front of the rest. `$__dollar:tt`
///    is a real `$`, so substituting it un-escapes the item.
/// 3. The output arms match `[META]` and `{ ITEM }` as one `tt` each, so the
///    item is not read again, and write the entry for every next shape.
///
/// Every call starts with the optional `@announce_format "2"`. The calls of
/// 2 and 3, which the trampoline makes to itself, always have it. Every call
/// after the first has `@__announce_self` or `@__announce_emit` after it, which
/// the routing arm cannot match: the three levels never loop. Anything else
/// ends at the catch-all.
fn single_arms(fallback: &Ident, v: &Variant) -> TokenStream {
    let Variant {
        meta,
        payload,
        needs_dollar,
    } = v;
    let dollar = if *needs_dollar {
        quote! { $__dollar:tt }
    } else {
        quote! { $__announce_ignored:tt }
    };
    let (format_pat, format_out) = (format_pat(), format_out());
    let mut out = quote! {
        (#format_pat @__announce_self { $($__announce_s:tt)* } @__announce_dollar { #dollar } $($__announce_a:tt)*) => {
            $($__announce_s)* ! { #format_out @__announce_emit [ #meta ] { #payload } $($__announce_a)* }
        };
    };
    // Only the trampoline makes this call, to itself: the prefix is always there.
    let emit = quote! { #format_out @__announce_emit $__announce_m:tt $__announce_i:tt };
    out.extend(expr_error_arm(&emit));
    out.extend(shape_arms(
        &emit,
        &|key| quote! { #key => $__announce_m $__announce_i },
        fallback,
    ));
    out.extend(quote! {
        (#format_pat $( ($($o:tt)*) )? [ $($hp:ident)? $(:: $hs:ident)* ! $($l:tt)* ] $($r:tt)*) => {
            $($hp)? $(:: $hs)* ! {
                #format_out
                @__announce_self { $($hp)? $(:: $hs)* } @__announce_dollar { $ }
                $( ($($o)*) )? [ $($hp)? $(:: $hs)* ! $($l)* ] $($r)*
            }
        };
    });
    out
}

/// The arm that the sentinel of the announcement calls (`NAME! { @announce_format "2"
/// @__announce_exists }`, see `sentinel::Sentinel`): it expands to nothing, and is first so
/// that no other arm sees it. The prefix is optional, as in every arm that a call from outside
/// reaches ([`format_pat`]): the bare `NAME! { @__announce_exists }` is taken as well.
pub(crate) fn exists_arm() -> TokenStream {
    let format_pat = format_pat();
    quote! { (#format_pat @__announce_exists) => {}; }
}

/// The arms of the chosen layout, and the catch-all error arm.
fn arms(fallback: &Ident, plain: &Variant, single: bool) -> TokenStream {
    let mut out = exists_arm();
    out.extend(if single {
        single_arms(fallback, plain)
    } else {
        direct_arms(fallback, plain)
    });
    // A call with this version that no arm took is malformed. A call with another version comes
    // from another `announce`: its error names both versions.
    let format_out = format_out();
    let (head, tail) = crate::format::format_error_parts();
    out.extend(quote! {
        (#format_out $($t:tt)*) => { compile_error! { #BAD_INPUT } };
        (@announce_format $__announce_v:literal $($t:tt)*) => {
            compile_error! { concat!(#head, stringify!($__announce_v), #tail) }
        };
        ($($t:tt)*) => { compile_error! { #BAD_INPUT } };
    });
    out
}

/// The trampoline: the generated macro and its re-export. The payload is made from `source` by
/// `pass` in one pass: the escaping of `$`, the rewriting of `crate::` and (for the tokens of a
/// [`Prepared`](super::Prepared)) the dropping of the marked attributes.
#[allow(clippy::too_many_arguments)]
pub(super) fn trampoline_with(
    ident: &Ident,
    vis: &Visibility,
    opts: &Options,
    owned: &OwnedAttrs,
    random: u64,
    (source, pass): (&TokenStream, Pass),
    extra_meta: TokenStream,
    t: &mut Timer,
) -> TokenStream {
    let h = hex(random);
    let macro_name = opts.macro_name.clone().unwrap_or_else(|| ident.clone());
    // `r#match` is not usable inside a longer identifier.
    let hidden = Ident::new(
        &format!("__announce_{}_{}", syn::ext::IdentExt::unraw(ident), h),
        Span::call_site(),
    );
    // The dummy of a derive step written without a name. One name for each trampoline, so two such
    // calls in one module collide: rustc's E0428 then says what to do.
    let fallback = Ident::new(
        &format!(
            "name_the_attribute_step_of_{}_{}",
            syn::ext::IdentExt::unraw(&macro_name),
            h
        ),
        Span::call_site(),
    );
    let export = matches!(vis, Visibility::Public(_));

    let mut meta_items: Vec<TokenStream> = opts
        .checks
        .iter()
        .chain(&opts.metas)
        .map(|c| quote! { #c })
        .collect();
    if !owned.is_empty() {
        meta_items.push(quote! { #owned });
    }
    if let Some(m) = &opts.mock {
        meta_items.push(quote! { mock(#m) });
    }
    if !extra_meta.is_empty() {
        meta_items.push(extra_meta);
    }
    // The META is escaped like the payload: a `$` of the author (`meta = p($r:expr)`) or of an
    // error of type-leak (the syntax of a part of the item) is no variable of the macro.
    let (meta, meta_count) = apply(
        &quote! { #(#meta_items),* },
        &Pass {
            cut: 0,
            watch: false,
            escape: true,
            krate: true,
        },
    );
    // The payload is made once, here, and shared by every arm (a stream is a
    // handle: quoting it again does not copy it).
    let (payload, counts) = apply(source, &pass);
    t.step("payload");
    let single = is_single(opts.layout, meta_count.tokens + counts.tokens);
    let plain = Variant {
        meta,
        payload,
        needs_dollar: counts.dollar || meta_count.dollar,
    };
    let arms = arms(&fallback, &plain, single);
    // A `pub` item exports its trampoline: `#[macro_export]` and a `pub use`. Rustc forbids
    // `#[macro_export]` in a proc-macro crate (which can export only `#[proc_macro*]`
    // functions), so there the trampoline is `pub(crate)`, as for a `pub(crate)` item. The
    // attribute is `cfg_attr` and the re-export is two items, because `cfg(proc_macro)` is
    // known only to the compiler that builds the defining crate, not here.
    let reexport = if export {
        quote! {
            #[doc(hidden)]
            #[allow(unused_imports)]
            #[cfg(not(proc_macro))]
            #vis use #hidden as #macro_name;
            #[doc(hidden)]
            #[allow(unused_imports)]
            #[cfg(proc_macro)]
            pub(crate) use #hidden as #macro_name;
        }
    } else {
        quote! {
            #[doc(hidden)]
            #[allow(unused_imports)]
            #vis use #hidden as #macro_name;
        }
    };
    let out = quote! {
        #[doc(hidden)]
        // The payload holds escaped `$crate` / `crate::` tokens (false
        // positive), and `pub` items in fn bodies are fine.
        #[allow(unknown_lints, clippy::crate_in_macro_def, non_local_definitions)]
        #(if export) { #[cfg_attr(not(proc_macro), macro_export)] }
        macro_rules! #hidden { #arms }
        #reexport
    };
    t.step("quote");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate::tests::{prepared, squash, token_count};
    use crate::generate::{plain, CFG, DOC};
    use proc_macro2::{Delimiter, TokenTree};

    /// The generated macro and its re-export, carrying `payload` (item tokens) with META = checks,
    /// `meta =` entries, `attrs(..)` (the owned attribute names), `mock(..)` and `extra_meta`. It
    /// goes through [`trampoline_with`] with the escaping only.
    fn trampoline(
        ident: &Ident,
        vis: &Visibility,
        opts: &Options,
        owned: &OwnedAttrs,
        random: u64,
        payload: TokenStream,
        extra_meta: TokenStream,
    ) -> TokenStream {
        let pass = Pass {
            cut: 0,
            watch: false,
            escape: true,
            krate: true,
        };
        trampoline_with(
            ident,
            vis,
            opts,
            owned,
            random,
            (&payload, pass),
            extra_meta,
            &mut Timer::off(),
        )
    }

    #[test]
    fn auto_layout_switches_above_the_threshold() {
        assert!(!is_single(Layout::Auto, 0));
        assert!(!is_single(Layout::Auto, SINGLE_COPY_THRESHOLD));
        assert!(is_single(Layout::Auto, SINGLE_COPY_THRESHOLD + 1));
        assert!(is_single(Layout::Auto, usize::MAX));
        // The option wins over the size.
        for size in [0, SINGLE_COPY_THRESHOLD, SINGLE_COPY_THRESHOLD + 1] {
            assert!(is_single(Layout::Single, size));
            assert!(!is_single(Layout::Direct, size));
        }
    }

    /// The generated macro for `payload` (`pub struct S { .. }`), as a string.
    fn emitted(layout: Layout, payload: TokenStream) -> String {
        let opts = Options {
            layout,
            ..Options::default()
        };
        let ident = Ident::new("S", Span::call_site());
        let vis: Visibility = syn::parse_quote!(pub);
        squash(trampoline(
            &ident,
            &vis,
            &opts,
            &OwnedAttrs::new(),
            1,
            payload,
            TokenStream::new(),
        ))
    }

    /// `pub struct S { f0: u8, .. }` with `n` fields, the first named `marker_zzz`.
    fn struct_of(n: usize) -> TokenStream {
        let fields = (0..n).map(|i| {
            let f = if i == 0 {
                Ident::new("marker_zzz", Span::call_site())
            } else {
                Ident::new(&format!("f{}", i), Span::call_site())
            };
            quote! { pub #f: u8, }
        });
        quote! { pub struct S { #(#fields)* } }
    }

    /// The trampoline of `S` with the visibility `vis`, as a string.
    fn emitted_with_vis(vis: Visibility) -> String {
        let ident = Ident::new("S", Span::call_site());
        squash(trampoline(
            &ident,
            &vis,
            &Options::default(),
            &OwnedAttrs::new(),
            1,
            struct_of(1),
            TokenStream::new(),
        ))
    }

    #[test]
    fn a_pub_trampoline_is_exported_only_outside_a_proc_macro_crate() {
        let out = emitted_with_vis(syn::parse_quote!(pub));
        // `#[macro_export]` is `cfg_attr`, never bare: rustc forbids it in a proc-macro crate.
        assert!(
            out.contains("#[cfg_attr(not(proc_macro),macro_export)]macro_rules!"),
            "{}",
            out
        );
        assert!(!out.contains("#[macro_export]"), "{}", out);
        // `pub use` outside a proc-macro crate, `pub(crate) use` in one.
        assert!(
            out.contains("#[cfg(not(proc_macro))]pubuse__announce_S_"),
            "{}",
            out
        );
        assert!(
            out.contains("#[cfg(proc_macro)]pub(crate)use__announce_S_"),
            "{}",
            out
        );
        assert_eq!(out.matches("asS;").count(), 2, "{}", out);
    }

    #[test]
    fn a_trampoline_that_is_not_pub_has_no_export_and_no_cfg() {
        for vis in [
            Visibility::Inherited,
            syn::parse_quote!(pub(crate)),
            syn::parse_quote!(pub(super)),
            syn::parse_quote!(pub(in crate::a)),
        ] {
            let shown = squash(&vis);
            let out = emitted_with_vis(vis);
            for banned in ["macro_export", "proc_macro", "cfg"] {
                assert!(!out.contains(banned), "`{}`: {}", shown, out);
            }
            assert_eq!(
                out.matches("use__announce_S_").count(),
                1,
                "`{}`: {}",
                shown,
                out
            );
            assert!(out.ends_with("asS;"), "`{}`: {}", shown, out);
        }
        let out = emitted_with_vis(syn::parse_quote!(pub(crate)));
        assert!(out.contains("pub(crate)use__announce_S_"), "{}", out);
    }

    #[test]
    fn direct_layout_copies_the_item_into_three_arms() {
        let out = emitted(Layout::Direct, struct_of(3));
        assert_eq!(out.matches("marker_zzz").count(), 3, "{}", out);
        assert!(!out.contains("__announce_emit"), "{}", out);
        // The derive route's prefix is optional in each arm and ignored;
        // without `$` in the item there is no re-invoking arm.
        assert_eq!(out.matches("@__announce_self{").count(), 3, "{}", out);
        assert!(!out.contains("__announce_dollar{$}"), "{}", out);
    }

    #[test]
    fn single_layout_holds_the_item_once() {
        let out = emitted(Layout::Single, struct_of(3));
        assert_eq!(out.matches("marker_zzz").count(), 1, "{}", out);
        // The item arm, the call it makes, and the output arms (three next shapes and the `(expr)`
        // error) matching the two groups as one `tt` each.
        assert_eq!(out.matches("@__announce_emit[").count(), 1, "{}", out);
        assert_eq!(
            out.matches("@__announce_emit$__announce_m:tt$__announce_i:tt")
                .count(),
            4,
            "{}",
            out
        );
        // One routing arm, which adds the self path and a real `$`.
        assert_eq!(
            out.matches("@__announce_self{$($hp)?$(::$hs)*}@__announce_dollar{$}")
                .count(),
            1,
            "{}",
            out
        );
    }

    #[test]
    fn single_layout_unescapes_dollar_only_in_the_item_arm() {
        let payload = quote! { pub mod m { macro_rules! k { ($($x:tt)*) => {}; } } };
        let out = emitted(Layout::Single, payload.clone());
        // The binder of the item arm, and the two `$` of the item.
        assert_eq!(out.matches("$__dollar").count(), 1 + 2, "{}", out);
        assert!(out.contains("@__announce_dollar{$__dollar:tt}"), "{}", out);
        // The direct layout needs the prefix in each of its arms.
        let out = emitted(Layout::Direct, payload);
        assert_eq!(
            out.matches("@__announce_dollar{$__dollar:tt}").count(),
            3,
            "{}",
            out
        );
    }

    #[test]
    fn a_dollar_in_the_meta_is_escaped_and_bound_like_one_in_the_payload() {
        // The payload has no `$`: the META alone needs the real `$` (`$r` is bound by the arms
        // themselves, `$x` by none), and `crate::` in it is `$crate::` still.
        let ident = Ident::new("S", Span::call_site());
        let vis: Visibility = syn::parse_quote!(pub);
        for layout in [Layout::Direct, Layout::Single] {
            let opts = Options {
                layout,
                ..Options::default()
            };
            let out = squash(trampoline(
                &ident,
                &vis,
                &opts,
                &OwnedAttrs::new(),
                1,
                struct_of(1),
                quote! { crate::k($r:expr, $($x:tt)*) },
            ));
            assert!(
                out.contains("$crate::k($__dollarr:expr,$__dollar($__dollarx:tt)*)"),
                "{}",
                out
            );
            // The `$` of the author is escaped, not left as the name of a variable.
            assert!(!out.contains("$r:expr"), "{}", out);
            assert!(out.contains("@__announce_dollar{$__dollar:tt}"), "{}", out);
        }
        // Without a `$` in either, the arms do not bind it.
        let out = emitted(Layout::Single, struct_of(1));
        assert!(!out.contains("$__dollar:tt"), "{}", out);
    }

    #[test]
    fn auto_layout_follows_the_size_of_the_item() {
        let small = emitted(Layout::Auto, struct_of(10));
        assert_eq!(small.matches("marker_zzz").count(), 3);
        // 5 tokens per field: `pub` `name` `:` `u8` `,`.
        let n = SINGLE_COPY_THRESHOLD / 5 + 10;
        let large = emitted(Layout::Auto, struct_of(n));
        assert_eq!(large.matches("marker_zzz").count(), 1);
        // Just below the threshold the item is still copied.
        let below = (SINGLE_COPY_THRESHOLD - 10) / 5;
        assert!(token_count(&struct_of(below)) <= SINGLE_COPY_THRESHOLD);
        let edge = emitted(Layout::Auto, struct_of(below));
        assert_eq!(edge.matches("marker_zzz").count(), 3);
    }

    #[test]
    fn meta_counts_towards_the_size() {
        // A small item with a large META is single too: META is held once.
        let opts = Options {
            layout: Layout::Auto,
            ..Options::default()
        };
        let ident = Ident::new("S", Span::call_site());
        let vis: Visibility = syn::parse_quote!(pub);
        let extra: TokenStream = std::iter::repeat(quote! { k(1, 2), })
            .take(SINGLE_COPY_THRESHOLD / 5)
            .flatten()
            .collect();
        let out = squash(trampoline(
            &ident,
            &vis,
            &opts,
            &OwnedAttrs::new(),
            1,
            quote! { pub struct S { pub marker_zzz: u8 } },
            extra,
        ));
        assert_eq!(out.matches("marker_zzz").count(), 1, "{}", out);
    }

    /// The arms of the `macro_rules!` in `ts`: the pattern and the transcriber of each.
    fn macro_arms(ts: TokenStream) -> Vec<(TokenStream, TokenStream)> {
        let mut it = ts.into_iter();
        for tt in it.by_ref() {
            if matches!(&tt, TokenTree::Ident(i) if i == "macro_rules") {
                break;
            }
        }
        it.next(); // `!`
        it.next(); // the name
        let body = match it.next() {
            Some(TokenTree::Group(g)) => g.stream(),
            other => panic!("the body of the macro: {:?}", other),
        };
        let mut arms = Vec::new();
        let mut it = body.into_iter();
        while let Some(pat) = it.next() {
            let pat = match pat {
                TokenTree::Group(g) => g.stream(),
                other => panic!("a pattern: {:?}", other),
            };
            it.next(); // `=`
            it.next(); // `>`
            let out = match it.next() {
                Some(TokenTree::Group(g)) => g.stream(),
                other => panic!("a transcriber: {:?}", other),
            };
            it.next(); // `;`
            arms.push((pat, out));
        }
        arms
    }

    /// The macro calls `path ! { .. }` in a transcriber that are not `macro_rules!` and
    /// `compile_error!`: the first tokens of their input, squashed.
    fn calls_in(ts: TokenStream, out: &mut Vec<String>) {
        let tts: Vec<TokenTree> = ts.into_iter().collect();
        for (i, tt) in tts.iter().enumerate() {
            if let TokenTree::Group(g) = tt {
                let after_bang =
                    i >= 1 && matches!(&tts[i - 1], TokenTree::Punct(p) if p.as_char() == '!');
                let skipped = i >= 2
                    && matches!(&tts[i - 2], TokenTree::Ident(n) if n == "macro_rules" || n == "compile_error");
                if after_bang && g.delimiter() == Delimiter::Brace && !skipped {
                    let head: Vec<TokenTree> = g.stream().into_iter().take(3).collect();
                    out.push(squash(head.into_iter().collect::<TokenStream>()));
                }
                calls_in(g.stream(), out);
            }
        }
    }

    #[test]
    fn every_call_of_a_trampoline_starts_with_the_format_prefix() {
        const PREFIX: &str = "@announce_format\"2\"";
        let with_dollar = quote! { pub mod m { macro_rules! k { ($($x:tt)*) => {}; } } };
        for (layout, payload) in [
            (Layout::Direct, struct_of(2)),
            (Layout::Direct, with_dollar.clone()),
            (Layout::Single, struct_of(2)),
            (Layout::Single, with_dollar),
        ] {
            let opts = Options {
                layout,
                ..Options::default()
            };
            let ident = Ident::new("S", Span::call_site());
            let vis: Visibility = syn::parse_quote!(pub);
            let t = trampoline(
                &ident,
                &vis,
                &opts,
                &OwnedAttrs::new(),
                1,
                payload,
                TokenStream::new(),
            );
            let arms = macro_arms(t);
            assert!(arms.len() >= 5, "{:?}", arms.len());
            let mut calls = 0;
            for (i, (pat, out)) in arms.iter().enumerate() {
                let pat = squash(pat.clone());
                // Every arm that a call from outside can reach takes the prefix as
                // optional (a call by hand has none), the arms that the trampoline
                // calls itself take it, two error arms take a malformed call of this
                // version and a call of another version, and the last arm takes anything.
                let last = i == arms.len() - 1;
                let errors = [
                    format!("{}$($t:tt)*", PREFIX),
                    "@announce_format$__announce_v:literal$($t:tt)*".to_string(),
                ];
                assert!(
                    last == (pat == "$($t:tt)*")
                        && (last
                            || errors.contains(&pat)
                            || pat.starts_with(&format!("$({})?", PREFIX))
                            || pat.starts_with(&format!("{}@__announce_emit", PREFIX))),
                    "{:?} arm {}: {}",
                    layout,
                    i,
                    pat
                );
                let mut found = Vec::new();
                calls_in(out.clone(), &mut found);
                for head in &found {
                    assert!(head.starts_with(PREFIX), "{:?} arm {}: {}", layout, i, head);
                }
                calls += found.len();
            }
            // At least the calls to the next element, in its three shapes.
            assert!(calls >= 3, "{:?}: {}", layout, calls);
        }
    }

    #[test]
    fn the_calls_that_a_trampoline_makes_to_itself_have_the_prefix_too() {
        let with_dollar = quote! { pub mod m { macro_rules! k { ($($x:tt)*) => {}; } } };
        // `direct` + `$`: the re-invoking arm adds a real `$` after the prefix.
        let out = emitted(Layout::Direct, with_dollar.clone());
        assert!(
            out.contains("!{@announce_format\"2\"@__announce_dollar{$}"),
            "{}",
            out
        );
        // `single`: the routing arm, and the call that carries the item.
        let out = emitted(Layout::Single, struct_of(2));
        assert!(
            out.contains(
                "!{@announce_format\"2\"@__announce_self{$($hp)?$(::$hs)*}@__announce_dollar{$}"
            ),
            "{}",
            out
        );
        assert!(
            out.contains("!{@announce_format\"2\"@__announce_emit["),
            "{}",
            out
        );
        // The emit arms take the call of the arm above, with the prefix.
        assert_eq!(
            out.matches("(@announce_format\"2\"@__announce_emit$__announce_m:tt$__announce_i:tt")
                .count(),
            4,
            "{}",
            out
        );
    }

    #[test]
    fn both_layouts_end_with_the_error_arms() {
        // A malformed call of this version and a call without the prefix get the one text; a call
        // with another version gets the error of the parsers, with the version it has.
        let (head, tail) = crate::format::format_error_parts();
        let version_arm = squash(quote! {
            (@announce_format $__announce_v:literal $($t:tt)*) => {
                compile_error! { concat!(#head, stringify!($__announce_v), #tail) }
            };
        });
        for layout in [Layout::Direct, Layout::Single] {
            let out = emitted(layout, struct_of(2));
            assert_eq!(
                out.matches(squash(BAD_INPUT).as_str()).count(),
                2,
                "{}",
                out
            );
            assert!(out.contains(&version_arm), "{}", out);
            assert!(out.contains(squash(DERIVE_IN_EXPR).as_str()), "{}", out);
        }
    }

    #[test]
    fn both_layouts_start_with_the_arm_of_the_sentinel() {
        // The arm that the sentinel's call matches is the first, so that no other arm sees it, also
        // with `$` in the payload. The prefix is optional there, so the bare call is taken too.
        for layout in [Layout::Direct, Layout::Single] {
            for payload in [struct_of(2), quote! { pub struct S { pub a: [u8; $n] } }] {
                let out = emitted(layout, payload);
                assert!(
                    out.contains(
                        "macro_rules!__announce_S_0000000000000001{($(@announce_format\"2\")?@__announce_exists)=>{};("
                    ),
                    "{}",
                    out
                );
                assert_eq!(out.matches("@__announce_exists").count(), 1, "{}", out);
            }
        }
    }

    #[test]
    fn the_payload_is_made_in_one_pass_from_the_printed_tree() {
        // docs and cfgs dropped, `$` escaped, `crate::` rewritten, all at once;
        // with the same result as the passes one after the other.
        let (prep, opts, owned) = prepared(
            quote! {
                /// doc
                #[cfg(a)]
                #[my_lib(crate::x)]
                pub struct S { #[cfg(b)] #[doc = "f"] pub a: crate::T, pub b: m!($x) }
            },
            "",
            &["my_lib"],
        );
        let ident = Ident::new("S", Span::call_site());
        let vis: Visibility = syn::parse_quote!(pub);
        let pass = Pass {
            cut: CFG | DOC,
            watch: true,
            escape: true,
            krate: true,
        };
        let one = trampoline_with(
            &ident,
            &vis,
            &opts,
            &owned,
            1,
            (&prep.printed, pass),
            TokenStream::new(),
            &mut Timer::off(),
        );
        let separately = trampoline(
            &ident,
            &vis,
            &opts,
            &owned,
            1,
            plain(&prep),
            TokenStream::new(),
        );
        assert_eq!(squash(&one), squash(&separately));
        let out = squash(&one);
        assert!(
            out.contains("=>[attrs(my_lib)]{#[my_lib($crate::x)]pubstructS{puba:$crate::T,pubb:m!($__dollarx)}}"),
            "{}",
            out
        );
    }
}
