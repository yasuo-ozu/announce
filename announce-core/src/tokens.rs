//! Small helpers on token streams and on the random ids of an announcement, shared by the
//! generation side and by [`format`](mod@crate::format).

use proc_macro2::{Group, Ident, Span, TokenStream, TokenTree};
use std::sync::atomic::{AtomicU64, Ordering};

/// A random id, unique within the process: the `RANDOM` of an announcement, and what
/// [`gensym`] makes its identifiers of. Write it with [`hex`].
pub(crate) fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.finish()
}

/// An id as 16 hex digits, the suffix of the generated names.
pub(crate) fn hex(random: u64) -> String {
    format!("{:016x}", random)
}

/// A random identifier `<prefix><16 hex digits>`, unique within the process.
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

/// An error at the announcement that is expanding, and the item as it was.
pub(crate) fn error_with_item(message: String, item: &TokenStream) -> TokenStream {
    let mut out = syn::Error::new(Span::call_site(), message).to_compile_error();
    // The stream as a whole, not its tokens: the groups without delimiters that the fragments of
    // a `macro_rules!` made in it stay as they are, and the parser does not add errors of its
    // own about the item.
    out.extend([item.clone()]);
    out
}

/// Whether `ts` has the identifier `word`, at any depth. An identifier is compared by its text, so
/// the raw `r#word` is not `word`.
pub(crate) fn contains_ident(ts: TokenStream, word: &str) -> bool {
    ts.into_iter().any(|tt| match tt {
        TokenTree::Ident(i) => i == word,
        TokenTree::Group(g) => contains_ident(g.stream(), word),
        _ => false,
    })
}

/// The tokens split at the commas of the top level (an empty entry is dropped).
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
            // The prefix and 16 hex digits.
            let text = id.to_string();
            assert!(text.starts_with("__x_"), "{}", text);
            assert!(text["__x_".len()..].chars().all(|c| c.is_ascii_hexdigit()));
            assert_eq!(text.len(), "__x_".len() + 16, "{}", text);
        }
        assert_ne!(a, b);
    }
}
