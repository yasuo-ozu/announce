//! A scan of the first tokens of an item, which tells its kind and name without
//! parsing it.
//!
//! `#[announce]` has to refuse an item it does not support (`fn`, `impl`, `mod
//! m;`, ..) at once, with the error that says what is supported. Everything
//! else about the item, its syntax included, is validated once, by `syn`, in the
//! `Capture` derive. So the attribute reads only the top-level tokens up to the
//! name: the outer attributes, the visibility, `unsafe` / `auto`, the keyword and
//! the identifier. It never looks inside a group, apart from the first token of
//! `pub( .. )`, and it never reads the generics, the fields or the body.

use proc_macro2::{Delimiter, Group, Ident, TokenStream, TokenTree};

/// The kinds of item that `#[announce]` supports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Struct,
    Enum,
    Union,
    Trait,
    Type,
    /// An inline module (`mod m { .. }`).
    Mod,
}

/// What the scan of an item found.
#[derive(Clone, Debug)]
pub(crate) struct Head {
    pub(crate) kind: Kind,
    pub(crate) ident: Ident,
    /// A `<` follows the name: the item has generic parameters (lifetimes included).
    pub(crate) generic: bool,
}

/// The error for an item of another kind. `generate::ident_vis` reports it as well, for an item
/// that has been parsed.
pub(crate) const UNSUPPORTED: &str =
    "#[announce] supports struct, enum, union, trait, type alias and inline mod items";

/// The error for `mod m;`. `generate::ident_vis` reports it as well.
pub(crate) const MOD_FILE: &str =
    "#[announce] supports only inline modules (`mod m { .. }`), not `mod m;`";

/// The top-level tokens of a stream, with the contents of the groups that have
/// no delimiter (`$item`, `$vis` fragments of a `macro_rules!` that calls
/// `#[announce]`) read in place, as `syn` does.
///
/// That is for reading: a group without delimiters acts like parentheses
/// (`&'static «dyn A + B»`), so tokens that are put out again must not go through
/// here. [`Flat::rest`] gives the tokens that are not read yet, with their groups.
struct Flat {
    stack: Vec<proc_macro2::token_stream::IntoIter>,
}

impl Flat {
    fn new(ts: TokenStream) -> Self {
        Flat {
            stack: vec![ts.into_iter()],
        }
    }

    /// The tokens that have not been read yet, as they are: the rest of the innermost
    /// group first, then the rest of each group around it. The groups without delimiters
    /// that are still ahead stay groups.
    fn rest(self) -> impl Iterator<Item = TokenTree> {
        self.stack.into_iter().rev().flatten()
    }
}

impl Iterator for Flat {
    type Item = TokenTree;

    fn next(&mut self) -> Option<TokenTree> {
        loop {
            match self.stack.last_mut()?.next() {
                None => {
                    self.stack.pop();
                }
                Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::None => {
                    self.stack.push(g.stream().into_iter())
                }
                Some(t) => return Some(t),
            }
        }
    }
}

fn is_ident(t: Option<&TokenTree>, word: &str) -> bool {
    matches!(t, Some(TokenTree::Ident(i)) if i == word)
}

fn is_punct(t: Option<&TokenTree>, c: char) -> bool {
    matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

/// Whether `inside` (the contents of the group after `pub`) is a restriction:
/// `crate`, `self`, `super` or `in path`.
fn is_restriction(inside: TokenStream) -> bool {
    match inside.into_iter().next() {
        Some(TokenTree::Ident(i)) => i == "crate" || i == "self" || i == "super" || i == "in",
        _ => false,
    }
}

/// Reads the kind and the name of the item `tokens`, or says why the item is not
/// supported. The errors are those of `generate::ident_vis`, at the whole item.
///
/// This is not a validation of the syntax: an item that this accepts can still
/// be rejected by the parse of the `Capture` derive.
pub(crate) fn head(tokens: &TokenStream) -> syn::Result<Head> {
    let unsupported = || syn::Error::new_spanned(tokens, UNSUPPORTED);
    let mut it = Flat::new(tokens.clone()).peekable();

    // Outer attributes: `#` and a bracketed group.
    while matches!(it.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '#') {
        it.next();
        match it.next() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket => {}
            _ => return Err(unsupported()),
        }
    }
    // Visibility: `pub`, `pub(crate)`, `pub(self)`, `pub(super)`, `pub(in path)`.
    if is_ident(it.peek(), "pub") {
        it.next();
        let restricted = matches!(
            it.peek(),
            Some(TokenTree::Group(g))
                if g.delimiter() == Delimiter::Parenthesis && is_restriction(g.stream())
        );
        if restricted {
            it.next();
        }
    }
    // `unsafe` (a trait, and a module in recent syntax), `auto` (a trait).
    let mut word = it.next();
    let mut qualified = false;
    if is_ident(word.as_ref(), "unsafe") {
        qualified = true;
        word = it.next();
    }
    if is_ident(word.as_ref(), "auto") {
        qualified = true;
        word = it.next();
        if !is_ident(word.as_ref(), "trait") {
            return Err(unsupported());
        }
    }
    let kind = match &word {
        Some(TokenTree::Ident(i)) => match i.to_string().as_str() {
            "struct" if !qualified => Kind::Struct,
            "enum" if !qualified => Kind::Enum,
            "trait" => Kind::Trait,
            "type" if !qualified => Kind::Type,
            "mod" => Kind::Mod,
            // `union` is a keyword only before a name: `union! { .. }` is a macro call.
            "union" if !qualified && matches!(it.peek(), Some(TokenTree::Ident(_))) => Kind::Union,
            _ => return Err(unsupported()),
        },
        _ => return Err(unsupported()),
    };
    let ident = match it.next() {
        Some(TokenTree::Ident(i)) => i,
        // `struct` without a name is a syntax error, which the parse of the derive reports.
        _ => return Err(unsupported()),
    };
    if kind == Kind::Mod
        && !matches!(it.peek(), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace)
    {
        // `mod m;` is not supported. Anything else after the name is a syntax error
        // that the parse of the derive reports.
        if is_punct(it.peek(), ';') || it.peek().is_none() {
            return Err(syn::Error::new_spanned(tokens, MOD_FILE));
        }
    }
    let generic = is_punct(it.peek(), '<');
    Ok(Head {
        kind,
        ident,
        generic,
    })
}

/// One outer attribute `#[..]` at the start of an item, as far as the scan reads it:
/// its path and its arguments, not the arguments' contents.
#[derive(Clone, Debug)]
pub(crate) struct OuterAttr {
    /// Index of the `#` in [`Outer::tts`]; the bracket group follows it.
    pub(crate) at: usize,
    /// The path starts with `::`.
    pub(crate) leading_colon: bool,
    /// The segments of the path (`x::y::announce`). Empty if the attribute does not
    /// have the form `path`, `path(..)`, `path[..]`, `path{..}` or `path = ..`.
    pub(crate) segments: Vec<Ident>,
    /// The tokens inside the brackets, and how many of them are the path.
    inner: Vec<TokenTree>,
    path_len: usize,
    /// The delimited group after the path, if there is one.
    pub(crate) args: Option<Group>,
}

impl OuterAttr {
    /// The path is just `name`.
    pub(crate) fn is_bare(&self, name: &str) -> bool {
        !self.leading_colon && self.segments.len() == 1 && self.segments[0] == name
    }

    /// The first segment of the path is one of `owned` (see `OwnedAttrs::owns`).
    pub(crate) fn is_owned_by(&self, owned: &crate::format::OwnedAttrs) -> bool {
        !self.leading_colon
            && self.segments.first().map_or(false, |s| {
                owned.contains(s.to_string().trim_start_matches("r#"))
            })
    }

    /// The tokens inside the brackets with the arguments replaced: the path, then
    /// `(args)` if `args` is not empty.
    pub(crate) fn with_args(&self, args: TokenStream) -> TokenStream {
        let mut out: TokenStream = self.inner[..self.path_len].iter().cloned().collect();
        if !args.is_empty() {
            out.extend([TokenTree::Group(Group::new(Delimiter::Parenthesis, args))]);
        }
        out
    }

    /// The attribute is the built-in `derive`: the bare `derive`, or its path in the std
    /// prelude (`::core::prelude::v1::derive`, `std::prelude::rust_2021::derive`).
    fn is_derive(&self) -> bool {
        let names: Vec<String> = self.segments.iter().map(|s| s.to_string()).collect();
        match names
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .as_slice()
        {
            ["derive"] => !self.leading_colon,
            [krate, "prelude", edition, "derive"] => {
                (*krate == "core" || *krate == "std")
                    && (*edition == "v1"
                        || edition.strip_prefix("rust_20").map_or(false, |y| {
                            y.len() == 2 && y.chars().all(|c| c.is_ascii_digit())
                        }))
            }
            _ => false,
        }
    }

    /// The attribute is a `derive`, or a `cfg_attr` that has one among the attributes it
    /// makes, at any depth. The condition of a `cfg_attr` is not evaluated: it may be false.
    pub(crate) fn has_derive(&self) -> bool {
        fn in_cfg_attr(args: TokenStream) -> bool {
            // The first entry is the condition.
            crate::tokens::split_commas(args)
                .into_iter()
                .skip(1)
                .any(|entry| {
                    let entry: TokenStream = entry.into_iter().collect();
                    parse_attr(0, &Group::new(Delimiter::Bracket, entry)).has_derive()
                })
        }
        self.is_derive()
            || (self.is_bare("cfg_attr")
                && self
                    .args
                    .as_ref()
                    .map_or(false, |g| in_cfg_attr(g.stream())))
    }
}

/// An item split into its outer attributes and the rest.
pub(crate) struct Outer {
    /// All the top-level tokens of the item. The attributes come first: `#` and `[..]`, one
    /// after the other. A group without delimiters is read in place up to the end of the
    /// attributes (`$item` is one such group, attributes included), and after them the tokens
    /// are as they were, those groups included (see [`outer`]).
    pub(crate) tts: Vec<TokenTree>,
    pub(crate) attrs: Vec<OuterAttr>,
    /// The stream that was read, as it was given (never iterated, so a macro that emits it
    /// again gives rustc what it gave: see [`Outer::needs_splice`]).
    original: TokenStream,
}

impl Outer {
    /// The index in `tts` where the attributes end.
    pub(crate) fn attrs_end(&self) -> usize {
        self.attrs.last().map_or(0, |a| a.at + 2)
    }

    /// The stream that [`outer`] read.
    pub(crate) fn original(&self) -> &TokenStream {
        &self.original
    }

    /// The indices of the attributes that derive ([`OuterAttr::has_derive`]).
    pub(crate) fn derives(&self) -> Vec<usize> {
        (0..self.attrs.len())
            .filter(|&k| self.attrs[k].has_derive())
            .collect()
    }

    /// Whether an item that is made again from these tokens loses something that only the
    /// stream that was read keeps, and the stream can be used instead: a group without delimiters
    /// after the attributes (a fragment of a `macro_rules!`, which acts like parentheses; a proc
    /// macro cannot give rustc one that the parser reads like that, only pass on the stream it
    /// got), and all the attributes at the top level of the stream, so that a `macro_rules!` can
    /// take them off one by one (`announce::__announce_splice`).
    ///
    /// This is a limitation: a stream that is one group with the attributes inside (the item of
    /// a `$item` fragment, where the macro that expands on it is given the group; rustc gives the
    /// attribute macros of an item the tokens of the item, so it is not what they get) has no
    /// attribute at the top level, and the item is made again from the tokens, which lose the
    /// groups inside it.
    pub(crate) fn needs_splice(&self) -> bool {
        let group =
            |t: &TokenTree| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::None);
        self.tts[self.attrs_end()..].iter().any(group)
            && top_level_attrs(&self.original) == self.attrs.len()
    }
}

/// The number of outer attributes (`#` and a bracketed group) at the start of `tokens`,
/// without opening a group that has no delimiters.
fn top_level_attrs(tokens: &TokenStream) -> usize {
    let mut it = tokens.clone().into_iter();
    let mut n = 0;
    while is_punct(it.next().as_ref(), '#') {
        match it.next() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket => n += 1,
            _ => break,
        }
    }
    n
}

/// Whether the item starts with an outer attribute: the cheap test that comes
/// before [`outer`].
pub(crate) fn starts_with_attr(tokens: &TokenStream) -> bool {
    is_punct(Flat::new(tokens.clone()).next().as_ref(), '#')
}

fn parse_attr(at: usize, group: &Group) -> OuterAttr {
    let inner: Vec<TokenTree> = group.stream().into_iter().collect();
    let colons = |i: usize| is_punct(inner.get(i), ':') && is_punct(inner.get(i + 1), ':');
    let leading_colon = colons(0);
    let mut i = if leading_colon { 2 } else { 0 };
    let mut segments = Vec::new();
    let mut dirty = false;
    while let Some(TokenTree::Ident(id)) = inner.get(i) {
        segments.push(id.clone());
        i += 1;
        if colons(i) {
            i += 2;
            // `a::` and then no name.
            dirty = !matches!(inner.get(i), Some(TokenTree::Ident(_)));
        } else {
            break;
        }
    }
    let path_len = i;
    let mut args = None;
    match inner.get(path_len) {
        // `path`, or `path = ..`.
        None => {}
        Some(TokenTree::Punct(p)) if p.as_char() == '=' => {}
        Some(TokenTree::Group(g)) if inner.len() == path_len + 1 => args = Some(g.clone()),
        _ => dirty = true,
    }
    if dirty || segments.is_empty() {
        segments.clear();
        args = None;
    }
    OuterAttr {
        at,
        leading_colon,
        segments,
        inner,
        path_len,
        args,
    }
}

/// Reads the outer attributes at the start of `tokens`.
///
/// A group without delimiters is opened only while the attributes are read: `$item` is such a
/// group, and has them inside. Where they end (the next token is not `#` and a `[..]`), the
/// rest of `tokens` goes into [`Outer::tts`] as it is, with its groups without delimiters. They
/// act like parentheses, so an item that is put out again from these tokens has to keep them:
/// `&'static «dyn A + B»` is not `&'static dyn A + B`.
pub(crate) fn outer(tokens: &TokenStream) -> Outer {
    let mut flat = Flat::new(tokens.clone());
    let mut tts: Vec<TokenTree> = Vec::new();
    let mut attrs = Vec::new();
    while let Some(first) = flat.next() {
        if !is_punct(Some(&first), '#') {
            tts.push(first);
            break;
        }
        match flat.next() {
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket => {
                attrs.push(parse_attr(tts.len(), &g));
                tts.push(first);
                tts.push(TokenTree::Group(g));
            }
            other => {
                tts.push(first);
                tts.extend(other);
                break;
            }
        }
    }
    tts.extend(flat.rest());
    Outer {
        tts,
        attrs,
        original: tokens.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> TokenStream {
        s.parse().unwrap()
    }

    fn ok(s: &str) -> (Kind, String) {
        let h = head(&ts(s)).unwrap_or_else(|e| panic!("{}: {}", s, e));
        (h.kind, h.ident.to_string())
    }

    fn err(s: &str) -> String {
        head(&ts(s))
            .err()
            .unwrap_or_else(|| panic!("{}", s))
            .to_string()
    }

    #[test]
    fn kinds_and_names() {
        assert_eq!(ok("struct S;"), (Kind::Struct, "S".into()));
        assert_eq!(ok("pub struct S { a: u8 }"), (Kind::Struct, "S".into()));
        assert_eq!(ok("pub(crate) struct S<T>(T);"), (Kind::Struct, "S".into()));
        assert_eq!(ok("pub(in a::b) enum E {}"), (Kind::Enum, "E".into()));
        assert_eq!(
            ok("pub(super) union U { a: u8 }"),
            (Kind::Union, "U".into())
        );
        assert_eq!(ok("pub(self) trait T {}"), (Kind::Trait, "T".into()));
        assert_eq!(ok("unsafe trait T {}"), (Kind::Trait, "T".into()));
        assert_eq!(ok("pub unsafe auto trait T {}"), (Kind::Trait, "T".into()));
        assert_eq!(ok("auto trait T {}"), (Kind::Trait, "T".into()));
        assert_eq!(ok("type A = u8;"), (Kind::Type, "A".into()));
        assert_eq!(ok("pub type A<T> = Vec<T>;"), (Kind::Type, "A".into()));
        assert_eq!(ok("pub mod m { }"), (Kind::Mod, "m".into()));
        assert_eq!(ok("mod m { fn f() {} }"), (Kind::Mod, "m".into()));
    }

    #[test]
    fn attributes_come_first() {
        assert_eq!(
            ok("#[derive(Clone)] #[doc = \"x\"] /// y\n pub struct S;"),
            (Kind::Struct, "S".into())
        );
        assert_eq!(ok("#[a] #[b(c)] trait T {}"), (Kind::Trait, "T".into()));
    }

    #[test]
    fn union_is_contextual() {
        assert_eq!(ok("union U { a: u8 }"), (Kind::Union, "U".into()));
        assert!(err("union! { }").contains("supports struct"));
        assert!(err("union::f();").contains("supports struct"));
    }

    #[test]
    fn raw_identifiers_and_keywords_as_names() {
        assert_eq!(ok("struct r#match;"), (Kind::Struct, "r#match".into()));
    }

    #[test]
    fn other_items_are_unsupported() {
        for src in [
            "fn f() {}",
            "pub fn f() {}",
            "const C: u8 = 0;",
            "static S: u8 = 0;",
            "impl S {}",
            "use a::b;",
            "extern crate a;",
            "macro_rules! m { () => {} }",
            "m!();",
            "unsafe impl T for S {}",
            "unsafe fn f() {}",
            "unsafe struct S;",
            "auto struct S;",
            "async fn f() {}",
            "union",
            "",
            "struct",
            "#[a] ",
        ] {
            let e = err(src);
            assert!(
                e.contains("supports struct, enum, union, trait, type alias and inline mod"),
                "{}: {}",
                src,
                e
            );
        }
    }

    #[test]
    fn generics_are_told_by_the_token_after_the_name() {
        for (src, generic) in [
            ("struct S;", false),
            ("pub struct S { a: u8 }", false),
            ("struct S(u8);", false),
            ("struct S where u8: Copy;", false),
            ("type S = Vec<u8>;", false),
            ("struct S<T>(T);", true),
            ("pub enum S<'a> { A(&'a u8) }", true),
            ("union S<T: Copy> { a: T }", true),
            ("trait S<T> {}", true),
            ("#[a] type S<T> = Vec<T>;", true),
        ] {
            assert_eq!(head(&ts(src)).unwrap().generic, generic, "{}", src);
        }
    }

    #[test]
    fn a_module_must_be_inline() {
        for src in ["mod m;", "pub mod m;", "#[a] mod m;"] {
            assert!(err(src).contains("only inline modules"), "{}", src);
        }
        assert!(head(&ts("mod m { }")).is_ok());
    }

    #[test]
    fn groups_without_delimiters_are_read_in_place() {
        use proc_macro2::Group;
        // `$vis struct S;` where `$vis` is `pub`, as a `macro_rules!` fragment.
        let vis = TokenTree::Group(Group::new(Delimiter::None, ts("pub")));
        let mut tokens = TokenStream::new();
        tokens.extend([vis]);
        tokens.extend(ts("struct S;"));
        let h = head(&tokens).unwrap();
        assert_eq!((h.kind, h.ident.to_string()), (Kind::Struct, "S".into()));
        // The whole item in one fragment.
        let all = TokenTree::Group(Group::new(Delimiter::None, ts("pub trait T {}")));
        let mut tokens = TokenStream::new();
        tokens.extend([all]);
        assert_eq!(head(&tokens).unwrap().kind, Kind::Trait);
    }

    /// A group without delimiters of the tokens `inner`.
    fn invisible(inner: &str) -> TokenTree {
        TokenTree::Group(Group::new(Delimiter::None, ts(inner)))
    }

    /// The groups without delimiters among `tts`, as the text of what they hold.
    fn invisible_groups(tts: &[TokenTree]) -> Vec<String> {
        tts.iter()
            .filter_map(|t| match t {
                TokenTree::Group(g) if g.delimiter() == Delimiter::None => {
                    Some(g.stream().to_string())
                }
                _ => None,
            })
            .collect()
    }

    /// The text of the tokens `tts`, without spaces, with a group without delimiters
    /// between `«` and `»`.
    fn text(tts: &[TokenTree]) -> String {
        let mut out = String::new();
        for t in tts {
            match t {
                TokenTree::Group(g) if g.delimiter() == Delimiter::None => {
                    let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                    out.push_str(&format!("«{}»", text(&inner)));
                }
                t => out.push_str(&t.to_string().split_whitespace().collect::<String>()),
            }
        }
        out
    }

    #[test]
    fn outer_keeps_the_groups_after_the_attributes() {
        // `#[a] pub type N = &'static «dyn A + B»;`: the group of a fragment inside the
        // item stays, it acts like parentheses.
        let mut tokens = ts("#[a] pub type N = &'static");
        tokens.extend([invisible("dyn A + B")]);
        tokens.extend(ts(";"));
        let o = outer(&tokens);
        assert_eq!(o.attrs.len(), 1);
        assert_eq!(o.attrs[0].at, 0);
        assert_eq!(o.attrs[0].segments[0].to_string(), "a");
        assert_eq!(o.attrs_end(), 2);
        assert_eq!(text(&o.tts[..2]), "#[a]");
        assert_eq!(invisible_groups(&o.tts[o.attrs_end()..]), ["dyn A + B"]);
        assert_eq!(text(&o.tts[o.attrs_end()..]), "pubtypeN=&'static«dynA+B»;");
    }

    #[test]
    fn outer_opens_the_group_of_an_item_fragment_for_its_attributes_only() {
        // `«#[a] #[b(1)] pub type N = &'static «dyn A + B»;»`: the whole item is a group,
        // attributes included. They are read inside, and the group of the type stays.
        let mut item = ts("#[a] #[b(1)] pub type N = &'static");
        item.extend([invisible("dyn A + B")]);
        item.extend(ts(";"));
        let mut tokens = TokenStream::new();
        tokens.extend([TokenTree::Group(Group::new(Delimiter::None, item))]);
        let o = outer(&tokens);
        let names: Vec<_> = o.attrs.iter().map(|a| a.segments[0].to_string()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(o.attrs.iter().map(|a| a.at).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(o.attrs_end(), 4);
        assert_eq!(text(&o.tts[..4]), "#[a]#[b(1)]");
        assert_eq!(invisible_groups(&o.tts[o.attrs_end()..]), ["dyn A + B"]);
        assert_eq!(text(&o.tts[o.attrs_end()..]), "pubtypeN=&'static«dynA+B»;");
    }

    #[test]
    fn outer_reads_the_attributes_through_nested_groups() {
        // `«« #[a] » #[b] pub struct S; » type X = u8;`: the rest of each group comes out in
        // order after the attributes, and the tokens after the groups after them.
        let inner = TokenTree::Group(Group::new(Delimiter::None, ts("#[a]")));
        let mut outer_group = TokenStream::new();
        outer_group.extend([inner]);
        outer_group.extend(ts("#[b] pub struct S;"));
        let mut tokens = TokenStream::new();
        tokens.extend([TokenTree::Group(Group::new(Delimiter::None, outer_group))]);
        tokens.extend(ts("type X = u8;"));
        let o = outer(&tokens);
        let names: Vec<_> = o.attrs.iter().map(|a| a.segments[0].to_string()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(text(&o.tts[o.attrs_end()..]), "pubstructS;typeX=u8;");
    }

    #[test]
    fn outer_may_open_or_keep_the_group_of_a_visibility() {
        // `#[a] «pub» struct S;`: the attribute is found, and the item is the same either way.
        let mut tokens = ts("#[a]");
        tokens.extend([invisible("pub")]);
        tokens.extend(ts("struct S;"));
        let o = outer(&tokens);
        assert_eq!(o.attrs.len(), 1);
        assert_eq!(o.attrs_end(), 2);
        let rest: String =
            text(&o.tts[o.attrs_end()..]).replace(|c: char| c == '«' || c == '»', "");
        assert_eq!(rest, "pubstructS;");
    }

    #[test]
    fn outer_without_attributes_keeps_the_groups_after_the_first_token() {
        let mut tokens = ts("type N =");
        tokens.extend([invisible("&'static dyn A")]);
        tokens.extend(ts(";"));
        let o = outer(&tokens);
        assert!(o.attrs.is_empty());
        assert_eq!(o.attrs_end(), 0);
        assert_eq!(invisible_groups(&o.tts), ["&'static dyn A"]);
        assert_eq!(text(&o.tts), "typeN=«&'staticdynA»;");
    }

    #[test]
    fn the_error_spans_the_whole_item() {
        // The same span as `Error::new_spanned(item, ..)` of the parsed item had.
        let e = head(&ts("fn f() {}")).err().unwrap();
        let again = syn::Error::new_spanned(ts("fn f() {}"), UNSUPPORTED);
        assert_eq!(e.to_string(), again.to_string());
    }
}
