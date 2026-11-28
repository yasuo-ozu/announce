//! Helpers that the unit tests of several modules share.

use proc_macro2::TokenStream;
use template_quote::ToTokens;

/// The tokens as text, without whitespace.
pub(crate) fn s(ts: impl ToTokens) -> String {
    ts.to_token_stream()
        .to_string()
        .split_whitespace()
        .collect()
}

pub(crate) fn norm(ts: &TokenStream) -> String {
    ts.to_string().split_whitespace().collect()
}

pub(crate) fn ts(s: &str) -> TokenStream {
    s.parse().unwrap()
}

fn dummy(args: &str, body: &str) -> TokenStream {
    ts(&format!(
        "#[derive(::l::announce::__private::Capture)] #[__announce({})] \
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

/// The sentinel of a struct `S` without generics (in the crate `::l::announce`), as
/// printed: it stands after the item.
pub(crate) const CHK: &str = "#[allow(deprecated)]const_:()={trait__AnnounceSentinel{}\
                   impl__AnnounceSentinelforSwhereS:::l::announce::Announce{}};";

/// The state group of a query for `S`, as `query` writes it, to feed `finish`.
pub(crate) fn finish_input(attr: &str, item: &str, answers: &str) -> TokenStream {
    ts(&format!(
        "@__announce_attrs [ ::l::announce::__private::finish! ] {{ [7u64; attr ({}) {{ {} }}] {} }}",
        attr, item, answers
    ))
}
