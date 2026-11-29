use proc_macro2::{Group, Ident, Span, TokenStream, TokenTree};
use std::sync::atomic::{AtomicU64, Ordering};

/// A random id, unique within the process: the `RANDOM` of an announcement.
pub(crate) fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.finish()
}

pub(crate) fn hex(random: u64) -> String {
    format!("{:016x}", random)
}

pub(crate) fn gensym(prefix: &str) -> Ident {
    Ident::new(
        &format!("{}{}", prefix, hex(random_u64())),
        Span::call_site(),
    )
}

/// The tokens with this span, but for `$crate` (its span is what tells the crate it names).
pub(crate) fn respan(ts: TokenStream, span: Span) -> TokenStream {
    ts.into_iter()
        .map(|mut tt| {
            match &mut tt {
                TokenTree::Group(g) => {
                    let mut ng = Group::new(g.delimiter(), respan(g.stream(), span));
                    ng.set_span(span);
                    *g = ng;
                }
                TokenTree::Ident(i) if i == "$crate" => {}
                t => t.set_span(span),
            }
            tt
        })
        .collect()
}

/// `path` without the generic arguments of its segments: a macro path cannot carry them.
pub(crate) fn without_arguments(mut path: syn::Path) -> syn::Path {
    for seg in &mut path.segments {
        seg.arguments = syn::PathArguments::None;
    }
    path
}

/// The path of an attribute, whatever its form (`#[p]`, `#[p(..)]` or `#[p = ..]`).
pub(crate) fn path_mut(attr: &mut syn::Attribute) -> &mut syn::Path {
    match &mut attr.meta {
        syn::Meta::Path(p) => p,
        syn::Meta::List(l) => &mut l.path,
        syn::Meta::NameValue(nv) => &mut nv.path,
    }
}

/// The errors as one `syn::Error` that holds them all, or `None` if there are none.
pub(crate) fn combined(errors: impl IntoIterator<Item = syn::Error>) -> Option<syn::Error> {
    errors.into_iter().reduce(|mut all, error| {
        all.combine(error);
        all
    })
}

pub(crate) fn error_with_item(message: String, item: &TokenStream) -> TokenStream {
    let mut out = syn::Error::new(Span::call_site(), message).to_compile_error();
    // Extend with the stream as a whole: the groups without delimiters that `macro_rules!`
    // fragments make stay intact, and the parser adds no errors of its own about the item.
    out.extend([item.clone()]);
    out
}

/// The tokens as text without whitespace: two streams of the same tokens have the same text,
/// however their spacing was written.
pub(crate) fn compact(ts: &TokenStream) -> String {
    ts.to_string().split_whitespace().collect()
}

/// Whether `ts` has the identifier `word` at any depth. A raw `r#word` is not `word`.
pub(crate) fn contains_ident(ts: TokenStream, word: &str) -> bool {
    ts.into_iter().any(|tt| match tt {
        TokenTree::Ident(i) => i == word,
        TokenTree::Group(g) => contains_ident(g.stream(), word),
        _ => false,
    })
}

/// Splits at the top-level commas; empty entries are dropped.
pub(crate) fn split_commas(ts: TokenStream) -> Vec<Vec<TokenTree>> {
    let mut out = vec![Vec::new()];
    for t in ts {
        match &t {
            TokenTree::Punct(p) if p.as_char() == ',' => out.push(Vec::new()),
            _ => out.last_mut().unwrap().push(t),
        }
    }
    out.retain(|e| !e.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_is_sixteen_lowercase_digits() {
        assert_eq!(hex(0), "0000000000000000");
        assert_eq!(hex(255), "00000000000000ff");
        assert_eq!(hex(u64::MAX), "ffffffffffffffff");
    }

    #[test]
    fn gensym_makes_a_fresh_identifier_with_the_prefix() {
        let (a, b) = (gensym("__x_"), gensym("__x_"));
        for id in [&a, &b] {
            let text = id.to_string();
            assert!(text.starts_with("__x_"), "{}", text);
            assert!(text["__x_".len()..].chars().all(|c| c.is_ascii_hexdigit()));
            assert_eq!(text.len(), "__x_".len() + 16, "{}", text);
        }
        assert_ne!(a, b);
    }
}
