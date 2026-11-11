//! The proc macros of [`announce`](https://docs.rs/announce). Use them through the
//! `announce` crate: the paths here are not a stable interface. The code behind
//! the macros is in `announce-core`. The references of
//! [`#[announce]`](https://docs.rs/announce/latest/announce/attr.announce.html),
//! [`define_repeater!`](https://docs.rs/announce/latest/announce/macro.define_repeater.html)
//! and [`signature_only!`](https://docs.rs/announce/latest/announce/macro.signature_only.html)
//! are in the `announce` crate.

use proc_macro::TokenStream;

#[proc_macro_attribute]
pub fn announce(attr: TokenStream, item: TokenStream) -> TokenStream {
    announce_core::announce(attr.into(), item.into()).into()
}

#[proc_macro]
pub fn define_repeater(input: TokenStream) -> TokenStream {
    announce_core::define_repeater(input.into()).into()
}

/// The runner: the attribute that `#[announce]` puts last among the attributes of an item,
/// which makes the trampoline when it expands, after the other macros on the item. Not
/// part of the API, never written by hand.
#[doc(hidden)]
#[proc_macro_attribute]
pub fn __announce_runner(attr: TokenStream, item: TokenStream) -> TokenStream {
    announce_core::run_announce(attr.into(), item.into()).into()
}

/// The end of the attribute query of `#[announce(check, ..)]`: the last element of the
/// list that the checks forward. Not part of the API, never written by hand
/// (`announce::helper::attrs` describes the query).
#[doc(hidden)]
#[proc_macro]
pub fn finish(input: TokenStream) -> TokenStream {
    announce_core::finish(input.into()).into()
}

/// The body of `announce::same_context!`, a callback that a caller puts in the chain. Not part
/// of the API: the `macro_rules!` of `announce` calls it with its `$crate`.
#[doc(hidden)]
#[proc_macro]
pub fn same_context_impl(input: TokenStream) -> TokenStream {
    announce_core::helper::same_context(input.into()).into()
}

#[doc(hidden)]
#[proc_macro_attribute]
pub fn remove(_attr: TokenStream, _item: TokenStream) -> TokenStream {
    TokenStream::new()
}

#[proc_macro]
pub fn signature_only(input: TokenStream) -> TokenStream {
    announce_core::helper::transformer(input.into(), |mut entry| {
        let mut item: syn::Item = syn::parse2(entry.item.clone())?;
        announce_core::helper::signature_only(&mut item);
        entry.item = template_quote::ToTokens::to_token_stream(&item);
        Ok(entry)
    })
    .into()
}

#[doc(hidden)]
#[proc_macro_derive(Capture, attributes(__announce))]
pub fn capture(input: TokenStream) -> TokenStream {
    match announce_core::capture(input.into()) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}
