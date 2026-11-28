//! Running a callback: [`callback()`], which parses the [`Input`] that a trampoline sends.

use crate::format::Input;
use proc_macro2::TokenStream;
use syn::Result;

/// Runs a callback: the body of a `#[proc_macro]` that receives definitions from
/// trampolines.
///
/// - `input` is the input of the proc macro, the tokens a trampoline sends. It is
///   parsed as an [`Input`]; see there for the shape.
/// - `f` is the callback itself. It gets the parsed [`Input`] by value and returns the
///   tokens to emit, or a `syn::Error`.
///
/// A `syn::Error` (the input does not parse as an [`Input`], it is the attribute query that
/// `#[announce]` sends to its checks ([`Input::is_attrs_query`]), or `f` fails) becomes a
/// `compile_error!` in the result, so the result can be returned from the proc macro
/// as it is.
///
/// ```
/// # use announce_core as announce;
/// # use announce::format::{Cont, Entry, Input};
/// # use proc_macro2 as proc_macro;
/// # fn needed(_: &Input) -> syn::Result<Vec<Cont>> {
/// #     Ok(vec![Cont::bang(syn::parse_quote!(a::Get))])
/// # }
/// # fn generate(entries: Vec<&Entry>) -> syn::Result<proc_macro::TokenStream> {
/// #     let n = entries.len();
/// #     Ok(template_quote::quote!(const COUNT: usize = #n;))
/// # }
/// /// Receives trait definitions.
/// # const _: &str = stringify! {
/// #[proc_macro]
/// # };
/// pub fn my_callback(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
///     announce::format::callback(input.into(), |input| {
///         // `input` is an `announce::format::Input`.
///         let entries = match input.gather(needed(&input)?) {
///             announce::format::Gather::Ready(e) => e,
///             announce::format::Gather::Fetch(ts) => return Ok(ts),
///         };
///         generate(entries)
///     })
///     .into()
/// }
/// #
/// # let out = my_callback(syn::parse_quote! { [cb!] a::Get! => [] { trait Get {} } });
/// # assert_eq!(out.to_string(), "const COUNT : usize = 1usize ;");
/// # let out = my_callback(syn::parse_quote! { [cb!] }).to_string();
/// # assert!(out.starts_with("a :: Get !") && out.contains("cb !"), "{}", out);
/// ```
///
/// The function can be tested with `proc_macro2` streams, because it does not use the
/// `proc_macro` crate:
///
/// ```
/// # use announce_core as announce;
/// use announce::format::callback;
/// use proc_macro2::TokenStream;
/// use template_quote::quote;
///
/// let run = |input: TokenStream| {
///     callback(input, |input| {
///         let name: syn::Ident = input.rest_as()?;
///         let n = input.entries.len();
///         Ok(quote!(const #name: usize = #n;))
///     })
///     .to_string()
/// };
/// // One definition, then the caller's tokens.
/// let out = run(syn::parse_quote! { [cb!] a::S! => [] { struct S; } COUNT });
/// assert_eq!(out, "const COUNT : usize = 1usize ;");
/// // Input that is not a callback input, and an error of the callback.
/// assert!(run(syn::parse_quote! { not a callback input }).contains("compile_error"));
/// assert!(run(syn::parse_quote! { [cb!] 1 + 1 }).contains("compile_error"));
/// // The attribute query is for checks: a callback that gets it reports an error.
/// let query = syn::parse_quote! { [a::check!, ::announce::__private::finish!] S! => [] { struct S; } COUNT };
/// assert!(run(query).contains("attribute query"));
/// ```
pub fn callback(input: TokenStream, f: impl FnOnce(Input) -> Result<TokenStream>) -> TokenStream {
    syn::parse2::<Input>(input)
        .and_then(|input| {
            input.refuse_query("callback")?;
            f(input)
        })
        .unwrap_or_else(|e| e.to_compile_error())
}
