//! Readers for the `name(key = value, ..)` META elements that announce writes
//! ([`TypeLeak`](crate::helper::TypeLeak)). A reader skips the keys it does not know, so a later
//! version can add keys. A value is skipped up to the next `,` that is outside groups and outside
//! `<..>` (so `Map<K, V>` is one value). A `<` that is never closed, as in `a < b`, ends at the
//! first `,` that starts the next element: `key =`.

use proc_macro2::{Ident, TokenTree};
use syn::ext::IdentExt;
use syn::parse::ParseStream;
use syn::{Error, Result, Token};

/// Reads `name(key = value, ..)`. `value` reads the value of a key and tells whether it knows
/// the key; a key it does not know, with or without a value, is skipped.
pub(crate) fn read_element(
    input: ParseStream,
    name: &str,
    value: impl FnMut(&str, ParseStream) -> Result<bool>,
) -> Result<Ident> {
    let ident: Ident = input.parse()?;
    if ident != name {
        let found = format!("expected `{}(..)`, found `{}`", name, ident);
        return Err(Error::new(ident.span(), found));
    }
    let args;
    syn::parenthesized!(args in input);
    read_keys(&args, value)?;
    Ok(ident)
}

/// Reads `key = value, ..` up to the end of `input`, as [`read_element`] does.
fn read_keys(
    input: ParseStream,
    mut value: impl FnMut(&str, ParseStream) -> Result<bool>,
) -> Result<()> {
    while !input.is_empty() {
        let key = Ident::parse_any(input)?.to_string();
        if input.parse::<Option<Token![=]>>()?.is_none() || !value(&key, input)? {
            skip_to_comma(input)?;
        }
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }
    }
    Ok(())
}

/// The value of `key`, or the error for a missing one.
pub(crate) fn need<T>(value: Option<T>, element: &Ident, key: &str) -> Result<T> {
    value.ok_or_else(|| {
        let missing = format!("missing `{}` in the `{}(..)` META", key, element);
        Error::new(element.span(), missing)
    })
}

/// Skips up to the next `,` outside groups and `<..>`, so a type like `Map<K, V>` is one value. A
/// `<` that is never closed (`a < b`) ends at the first `,` that starts the next element (`key =`).
fn skip_to_comma(input: ParseStream) -> Result<()> {
    let (mut depth, mut arrow) = (0usize, false);
    while !input.is_empty() && !(input.peek(Token![,]) && (depth == 0 || element_follows(input))) {
        let c = match input.parse::<TokenTree>()? {
            TokenTree::Punct(p) => Some(p.as_char()),
            _ => None,
        };
        match c {
            Some('<') => depth += 1,
            Some('>') if !arrow => depth = depth.saturating_sub(1),
            _ => {}
        }
        arrow = c == Some('-');
    }
    Ok(())
}

/// Whether the `,` at `input` is followed by the next element: `key =`.
fn element_follows(input: ParseStream) -> bool {
    let rest = input.fork();
    rest.parse::<Token![,]>().is_ok() && rest.peek(Ident::peek_any) && rest.peek2(Token![=])
}
