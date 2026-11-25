//! The sentinel of an announcement, and what stands in for what it needs when the
//! generation fails. See the docs of `runner`.

use crate::generate::exists_arm;
use crate::options::Options;
use crate::scan;
use crate::tokens::{hex, respan};
use proc_macro2::{Ident, Span, TokenStream};
use template_quote::quote;

/// What the announcement that puts the runner on an item emits next to the item, to fail
/// at the definition if the runner never runs (a macro below `#[announce]` that returns
/// the item without its attributes drops the runner, and then nothing is announced).
///
/// - [`Sentinel::Impl`]: `const _: () = { trait __AnnounceSentinel {}
///   impl __AnnounceSentinel for S where S: ANNOUNCE::Announce {} };`. It needs the runner to
///   implement `Announce` for a type that can be named without reading generics: a struct,
///   enum or union without generic parameters, announced without `mock` and
///   `emit_item = false`. The bound is in a `where` clause so that the sentinel is not a use
///   of `S` for the dead-code lint.
/// - [`Sentinel::Macro`]: `NAME! { @announce_format "1" @__announce_exists }`, a call of the
///   trampoline, which has an arm for it. Everything else.
///
/// Both are items (or statements) that expand right after the item, and the first one that
/// cannot be resolved is the error: `Announce` is not implemented for `S`, or "cannot find
/// macro `NAME`", at the name of the item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sentinel {
    Impl,
    Macro,
}

impl Sentinel {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Sentinel::Impl => "impl",
            Sentinel::Macro => "macro",
        }
    }

    /// The sentinel of two runners that are merged: `Impl` wins, as it is the one that
    /// the options can break.
    pub(crate) fn merge(target: Option<Sentinel>, folder: Option<Sentinel>) -> Option<Sentinel> {
        match (target, folder) {
            (Some(Sentinel::Impl), _) | (_, Some(Sentinel::Impl)) => Some(Sentinel::Impl),
            (a, b) => a.or(b),
        }
    }

    /// The word that tells the `Capture` derive, in its `#[__announce(..)]`, which
    /// stand-in to emit if it fails.
    pub(crate) fn capture_word(self) -> &'static str {
        match self {
            Sentinel::Impl => "sentinel_impl",
            Sentinel::Macro => "sentinel_macro",
        }
    }

    pub(crate) fn from_capture_word(word: &str) -> Option<Sentinel> {
        match word {
            "sentinel_impl" => Some(Sentinel::Impl),
            "sentinel_macro" => Some(Sentinel::Macro),
            _ => None,
        }
    }

    pub(crate) fn from_word(word: &str) -> Option<Sentinel> {
        match word {
            "impl" => Some(Sentinel::Impl),
            "macro" => Some(Sentinel::Macro),
            _ => None,
        }
    }

    /// The sentinel that an announcement with these options makes for this item.
    pub(crate) fn of(head: &scan::Head, opts: &Options) -> Sentinel {
        let adt = matches!(
            head.kind,
            scan::Kind::Struct | scan::Kind::Enum | scan::Kind::Union
        );
        if adt && !head.generic && opts.mock.is_none() && opts.emit_item {
            Sentinel::Impl
        } else {
            Sentinel::Macro
        }
    }

    /// The sentinel itself. `cfgs` are the `#[cfg(..)]` attributes of the item, which the
    /// sentinel has to have too (an item that is `cfg`'d out is not announced).
    pub(crate) fn tokens(
        self,
        head: &scan::Head,
        opts: &Options,
        cfgs: &TokenStream,
    ) -> TokenStream {
        match self {
            Sentinel::Impl => {
                let announce = opts.announce();
                let ident = &head.ident;
                // The bound has the span of the name of the item, so that its error is
                // reported there, not at the attribute.
                let bound = respan(quote! { #announce::Announce }, ident.span());
                quote! {
                    #cfgs
                    #[allow(deprecated)]
                    const _: () = {
                        trait __AnnounceSentinel {}
                        impl __AnnounceSentinel for #ident where #ident: #bound {}
                    };
                }
            }
            Sentinel::Macro => {
                let name = opts
                    .macro_name
                    .clone()
                    .unwrap_or_else(|| head.ident.clone());
                let format = crate::format::format_prefix();
                quote! { #cfgs #name! { #format @__announce_exists } }
            }
        }
    }
}

/// What stands in for the trampoline and the `Announce` impl when `generate` has failed
/// (after its error), for the sentinel of the announcement ([`Sentinel`]) to find: the
/// impl, or a macro with the arm of the sentinel only. Without it the sentinel would report a
/// second error, about what the first one has already said.
pub(crate) fn sentinel_stub(
    sentinel: Sentinel,
    ident: &Ident,
    opts: &Options,
    random: u64,
) -> TokenStream {
    match sentinel {
        Sentinel::Impl => {
            let announce = opts.announce();
            quote! {
                #[allow(deprecated)]
                impl #announce::Announce for #ident {}
            }
        }
        Sentinel::Macro => {
            let name = opts.macro_name.clone().unwrap_or_else(|| ident.clone());
            let hidden = Ident::new(
                &format!("__announce_stub_{}", hex(random)),
                Span::call_site(),
            );
            let arm = exists_arm();
            quote! {
                #[doc(hidden)]
                #[allow(unused_macros)]
                macro_rules! #hidden { #arm }
                #[doc(hidden)]
                #[allow(unused_imports)]
                use #hidden as #name;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::s as squash;

    #[test]
    fn the_stand_ins_for_a_failed_generate_satisfy_the_sentinel() {
        let ident = Ident::new("S", Span::call_site());
        let opts: Options = syn::parse2(quote! { announce = ::l::announce }).unwrap();
        // The `Announce` impl for the check, or a macro with the arm of the sentinel.
        let out = squash(sentinel_stub(Sentinel::Impl, &ident, &opts, 7));
        assert_eq!(out, "#[allow(deprecated)]impl::l::announce::AnnounceforS{}");
        let out = squash(sentinel_stub(Sentinel::Macro, &ident, &opts, 7));
        assert!(
            out.contains(
                "macro_rules!__announce_stub_0000000000000007{($(@announce_format\"1\")?@__announce_exists)=>{};}"
            )
                && out.ends_with("use__announce_stub_0000000000000007asS;"),
            "{}",
            out
        );
        // Under the name of the trampoline.
        let opts: Options = syn::parse2(quote! { macro_name = N }).unwrap();
        let out = squash(sentinel_stub(Sentinel::Macro, &ident, &opts, 7));
        assert!(
            out.ends_with("use__announce_stub_0000000000000007asN;"),
            "{}",
            out
        );
    }
}
