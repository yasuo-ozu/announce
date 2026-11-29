use proc_macro2::{Ident, Span, TokenStream};
use template_quote::ToTokens;

/// The tokens as text, without whitespace.
pub(crate) fn s(ts: impl ToTokens) -> String {
    ts.to_token_stream()
        .to_string()
        .split_whitespace()
        .collect()
}

/// The names as identifiers: `&["a", "r#b"]` is `a` and `b` (a raw identifier is made plain).
pub(crate) fn idents(names: &[&str]) -> Vec<Ident> {
    names
        .iter()
        .map(|n| Ident::new(n.strip_prefix("r#").unwrap_or(n), Span::call_site()))
        .collect()
}

pub(crate) fn norm(ts: &TokenStream) -> String {
    ts.to_string().split_whitespace().collect()
}

pub(crate) fn ts(s: &str) -> TokenStream {
    s.parse().unwrap()
}

/// The capture dummy of the announcement 7 for the arguments `args` of a runner (the version
/// is written before them) and the item `body`.
fn dummy(args: &str, body: &str) -> TokenStream {
    ts(&format!(
        "#[derive(::l::announce::__private::Capture)] \
         #[__announce(7u64; __announce_format_version = \"2\", {})] \
         #[::l::announce::__private::remove] #[allow(dead_code, non_camel_case_types)] \
         enum __AnnounceCap_0 {{ V = {{ {} 0 }} }}",
        args, body
    ))
}

/// `#[derive(..)]` is not part of what a derive macro receives.
pub(crate) fn derive_input(args: &str, body: &str) -> TokenStream {
    let mut it = dummy(args, body).into_iter();
    it.next();
    it.next();
    it.collect()
}

/// The sentinel of a struct `S` without generics, as printed.
pub(crate) const CHK: &str = "#[allow(deprecated)]const_:()={trait__AnnounceSentinel{}\
                   impl__AnnounceSentinelforSwhereS:::l::announce::Announce{}};";

/// The query for `S` as the last check forwards it to `finish!`: the one entry, with the META
/// `answers` (the `attrs(..)` elements of the checks, separated by commas), and the state of
/// `#[announce]` in REST.
pub(crate) fn finish_input(attr: &str, item: &str, answers: &str) -> TokenStream {
    ts(&format!(
        "@announce_format \"2\" [ ::l::announce::__private::finish! ] S! => [ {} ] {{ {} }} {{ {} }}",
        answers, item, attr
    ))
}
