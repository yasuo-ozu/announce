//! The call that a check receives: the attribute query or its own input.

use crate::format::{parse_format, Input};
use syn::parse::{Parse, ParseStream};
use syn::{Result, Token};

/// What a proc-macro check receives: the attribute query, or its own input (`(ARGS), ITEM`).
/// Both may start with the prefix `@announce_format "2"`.
///
/// - `(ARGS), ITEM` (a group in parentheses, then a comma) is the check's own input,
///   [`CheckInput`](crate::check::CheckInput).
/// - Any other call is parsed as an [`Input`]. The attribute query of `#[announce]` is one: an
///   `Input` with one entry (see [`Input::is_attrs_query`]). Answer it with [`Input::answer`].
///
/// [`checker`](crate::check::checker) parses this and answers the query for you.
#[allow(clippy::large_enum_variant)]
pub enum CheckCall {
    /// The query of `#[announce]`: answer it with [`Input::answer`].
    Query(Input),
    /// The check itself.
    Run(crate::check::CheckInput),
}

impl Parse for CheckCall {
    fn parse(input: ParseStream) -> Result<Self> {
        // Both forms may start with `@announce_format "2"`: look behind it.
        let ahead = input.fork();
        parse_format(&ahead)?;
        if ahead.peek(syn::token::Paren) {
            let _group: proc_macro2::Group = ahead.parse()?;
            if ahead.peek(Token![,]) {
                return Ok(CheckCall::Run(input.parse()?));
            }
        }
        Ok(CheckCall::Query(input.parse()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::s;

    #[test]
    fn a_check_call_is_a_query_or_its_input() {
        let q: CheckCall = syn::parse_quote! {
            [ c!, f::__private::finish! ] S! => [] { struct S; } { st }
        };
        match q {
            CheckCall::Query(i) => assert!(i.is_attrs_query()),
            _ => panic!(),
        }
        let r: CheckCall = syn::parse_quote! { (a, b), struct S; };
        match r {
            CheckCall::Run(i) => assert_eq!(s(i.args), "a,b"),
            _ => panic!(),
        }
        // With the prefix, too.
        let r: CheckCall = syn::parse_quote! { @announce_format "2" (), struct S; };
        assert!(matches!(r, CheckCall::Run(_)));
        let q: CheckCall = syn::parse_quote! { @announce_format "2" [ c!, f! ] };
        assert!(matches!(q, CheckCall::Query(_)));
    }

    #[test]
    fn a_group_that_is_not_followed_by_a_comma_is_not_the_input_of_a_check() {
        // The options group of an `Input`.
        let c: CheckCall = syn::parse_quote! { (expr) [ c!, f! ] a::S! => [] { struct S; } };
        assert!(matches!(c, CheckCall::Query(_)));
        // Neither form: an error.
        assert!(syn::parse2::<CheckCall>(template_quote::quote! { not a check call }).is_err());
    }
}
