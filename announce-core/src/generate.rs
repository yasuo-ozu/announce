mod arms;
mod emit;

pub(crate) use arms::exists_arm;
pub(crate) use emit::{emit, real_item};

use crate::format::OwnedAttrs;
use crate::options::Options;
use crate::scan::{MOD_FILE, UNSUPPORTED};
use proc_macro2::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};
use syn::visit_mut::VisitMut;
use syn::{Item, Result, Visibility};
use template_quote::ToTokens;

/// Name, visibility and kind check of a supported item.
pub(crate) fn ident_vis(item: &Item) -> Result<(Ident, Visibility)> {
    Ok(match item {
        Item::Struct(i) => (i.ident.clone(), i.vis.clone()),
        Item::Enum(i) => (i.ident.clone(), i.vis.clone()),
        Item::Union(i) => (i.ident.clone(), i.vis.clone()),
        Item::Trait(i) => (i.ident.clone(), i.vis.clone()),
        Item::Type(i) => (i.ident.clone(), i.vis.clone()),
        Item::Mod(i) if i.content.is_some() => (i.ident.clone(), i.vis.clone()),
        Item::Mod(i) => return Err(syn::Error::new_spanned(i, MOD_FILE)),
        other => return Err(syn::Error::new_spanned(other, UNSUPPORTED)),
    })
}

// ---------------------------------------------------------------------------
// The attributes that do not stay, and the passes over the tokens.
//
// The item is parsed once. A pass over the tree marks
// the attributes that some copy of the item loses, the tree is printed once,
// and each copy is made from the printed tokens by a pass that drops the marked
// attributes it does not keep. The pass that makes the payload also escapes `$`,
// rewrites `crate::` and counts the tokens.
// ---------------------------------------------------------------------------

/// The name that stands in for a `#[cfg]` (all copies lose it).
const CUT_CFG: &str = "__announce_cut_cfg";
/// The first segment put before the path of a string doc attribute (the payload
/// and the checks lose it, unless `docs = true`).
const CUT_DOC: &str = "__announce_cut_doc";
/// The first segment put before the path of an owned attribute (the copies that
/// rustc compiles lose it).
const CUT_OWN: &str = "__announce_cut_own";

const CFG: u8 = 1;
const DOC: u8 = 2;
const OWN: u8 = 4;

/// Which kinds of attribute the tree has marks of.
#[derive(Clone, Copy, Debug, Default)]
struct Found {
    cfg: bool,
    doc: bool,
    own: bool,
}

impl Found {
    fn any(self) -> bool {
        self.cfg || self.doc || self.own
    }
}

/// A string doc attribute: `#[doc = ".."]`, which is what `///`, `//!`, `/** */`
/// and an explicit `#[doc = ".."]` all are, also `#[doc = include_str!(..)]`.
/// The list forms (`#[doc(hidden)]`, `#[doc(alias = "x")]`, `#[doc(inline)]`,
/// `#[doc(cfg(..))]`, ..) are not: they steer rustdoc, not the reader.
fn is_doc_string(a: &syn::Attribute) -> bool {
    a.path().is_ident("doc") && matches!(a.meta, syn::Meta::NameValue(_))
}

/// Marks, at any depth that syn parses (the item, its fields, variants, generic
/// parameters, trait items, and everything inside an inline `mod`, inner
/// attributes included; not inside macro invocations and `macro_rules!` bodies,
/// which are only tokens), the attributes that some copy of the item loses:
///
/// - `#[cfg(..)]`: after the derive's cfg evaluation every one still present is
///   true; a consumer would evaluate it again with its own settings. Lost by every
///   copy (the path becomes [`CUT_CFG`]).
/// - a string doc attribute, unless `docs = true`: lost by the payload and the
///   checks (the path gets the segment [`CUT_DOC`] in front).
/// - an attribute of an owned name: lost by the copies that rustc compiles (the
///   path gets the segment [`CUT_OWN`] in front).
///
/// `syn`'s `VisitMut` can change an attribute but not take it out of its list (the
/// hook for that is recent), so an attribute is renamed here and dropped from
/// the printed tokens later (see `remove_attributes` in `format/owned.rs`, which does
/// the same and then parses the item again; this does not).
///
/// It also makes the parentheses that a group without delimiters stands for (what a `$t:ty` or
/// `$e:expr` of a `macro_rules!` is), where they matter and rustc does not lint them, in the tree
/// and so in the tokens it prints: see [`paren_type`] and [`paren_operands`], which
/// [`parenthesized`] uses as well.
struct Marker<'a> {
    keep_docs: bool,
    owned: &'a OwnedAttrs,
    found: Found,
    /// A group without delimiters was made a parenthesized type or expression.
    grouped: bool,
}

/// Whether an expression cannot bind looser than an operator: it needs no parentheses as the
/// operand of one. A group of such an expression is one as well.
fn atomic(e: &syn::Expr) -> bool {
    use syn::Expr::*;
    match e {
        Group(g) => atomic(&g.expr),
        Lit(_) | Path(_) | Paren(_) | Call(_) | MethodCall(_) | Field(_) | Index(_) | Macro(_)
        | Block(_) | Unsafe(_) | Const(_) | Tuple(_) | Array(_) | Struct(_) | Repeat(_) | If(_)
        | Match(_) | Loop(_) | While(_) | ForLoop(_) | TryBlock(_) | Async(_) | Try(_)
        | Await(_) => true,
        _ => false,
    }
}

/// `operand`, if it is a group of an expression that is not [`atomic`], as a parenthesized
/// expression. Whether it was made one.
fn parenthesize(operand: &mut syn::Expr) -> bool {
    if let syn::Expr::Group(g) = operand {
        if !atomic(&g.expr) {
            let paren_token = syn::token::Paren(g.group_token.span);
            let expr = std::mem::replace(
                &mut g.expr,
                Box::new(syn::Expr::Verbatim(TokenStream::new())),
            );
            let attrs = std::mem::take(&mut g.attrs);
            *operand = syn::Expr::Paren(syn::ExprParen {
                attrs,
                paren_token,
                expr,
            });
            return true;
        }
    }
    false
}

/// A type that a `macro_rules!` fragment made (`$t:ty`) is a group without delimiters, which
/// acts like parentheses where rustc parses it (`&'static $t` with `dyn A + B` is
/// `&'static (dyn A + B)`) but not where a macro emits it again: rustc skips such a group
/// that a proc macro made, and `&'static dyn A + B` is an error. A callback gets the tokens
/// of the copy and prints them (or a `syn` tree of them, where the group is a `Type::Group`),
/// so the copy has the parentheses that the group stands for, for a trait object and an
/// `impl` type with several bounds: the types whose `+` binds to what is around them. Any
/// other type stays a group, as parentheses around it are not needed, and rustc's
/// `unused_parens` reports them (`Option<(u8)>`, a field of type `(u8)`).
///
/// `ty` is visited already (its parts are). Whether it was made a parenthesized type.
fn paren_type(ty: &mut syn::Type) -> bool {
    let needs = |g: &syn::TypeGroup| match &*g.elem {
        syn::Type::TraitObject(_) => true,
        syn::Type::ImplTrait(i) => i.bounds.len() > 1,
        _ => false,
    };
    if let syn::Type::Group(g) = ty {
        if needs(g) {
            let paren_token = syn::token::Paren(g.group_token.span);
            let elem = std::mem::replace(
                &mut g.elem,
                Box::new(syn::Type::Verbatim(TokenStream::new())),
            );
            *ty = syn::Type::Paren(syn::TypeParen { paren_token, elem });
            return true;
        }
    }
    false
}

/// The same for an expression (`$e:expr`): `1 + 2` in `$e * 3` is `(1 + 2) * 3`. Only a group
/// that is the operand of an operator (a binary or unary one, a cast, a reference, the base
/// of a field, an index or a method call, the callee, `?` and `.await`, the ends of a range)
/// and that is not [`atomic`] is made parentheses, in the parent, after its operands. The
/// others stay groups: `let x = (1 + 2);`, a block with `(1 + 2)` as its value and `[u8; (2)]`
/// are reported by `unused_parens`.
///
/// `e` is visited already (its operands are). Whether an operand was made a parenthesized
/// expression.
fn paren_operands(e: &mut syn::Expr) -> bool {
    use syn::Expr::*;
    match e {
        Binary(b) => {
            let left = parenthesize(&mut b.left);
            let right = parenthesize(&mut b.right);
            left || right
        }
        Unary(u) => parenthesize(&mut u.expr),
        Cast(c) => parenthesize(&mut c.expr),
        Reference(r) => parenthesize(&mut r.expr),
        Field(f) => parenthesize(&mut f.base),
        MethodCall(m) => parenthesize(&mut m.receiver),
        Index(i) => parenthesize(&mut i.expr),
        Try(t) => parenthesize(&mut t.expr),
        Await(a) => parenthesize(&mut a.base),
        Call(c) => parenthesize(&mut c.func),
        Range(r) => {
            let mut made = false;
            for end in [&mut r.start, &mut r.end].into_iter().flatten() {
                made |= parenthesize(end);
            }
            made
        }
        _ => false,
    }
}

/// Only the parentheses of [`paren_type`] and [`paren_operands`], in the tree of an item: no
/// attribute is marked, and none is visited (`#[doc = $e]` takes no parentheses).
#[derive(Default)]
struct Parens {
    /// A group without delimiters was made a parenthesized type or expression.
    made: bool,
}

impl VisitMut for Parens {
    fn visit_type_mut(&mut self, ty: &mut syn::Type) {
        syn::visit_mut::visit_type_mut(self, ty);
        self.made |= paren_type(ty);
    }

    fn visit_expr_mut(&mut self, e: &mut syn::Expr) {
        syn::visit_mut::visit_expr_mut(self, e);
        self.made |= paren_operands(e);
    }

    fn visit_attribute_mut(&mut self, _: &mut syn::Attribute) {}
}

/// Whether `tokens` has a group without delimiters, at any depth: what a fragment of a
/// `macro_rules!` is.
fn has_invisible_group(tokens: &TokenStream) -> bool {
    tokens.clone().into_iter().any(|t| match t {
        TokenTree::Group(g) => g.delimiter() == Delimiter::None || has_invisible_group(&g.stream()),
        _ => false,
    })
}

/// The item `tokens` with the parentheses that the groups without delimiters in it stand for
/// (see [`paren_type`] and [`paren_operands`]), printed, or `None`: the caller keeps `tokens`
/// as they are. That is so when no group was made parentheses (`tokens` have none, or each is
/// of a type or an expression that needs none, or is in a place that syn does not parse), and
/// when `tokens` are not an item that syn parses (the error is reported where the item is
/// parsed for good).
///
/// The tokens that a proc macro emits again have no group of that kind: rustc skips it, and
/// gives the next macro the tokens without it. So a macro that cannot pass the item on as a
/// whole (the checks forward it inside the query, as tokens they read) makes the parentheses
/// first, while it still gets the groups.
pub(crate) fn parenthesized(tokens: &TokenStream) -> Option<TokenStream> {
    if !has_invisible_group(tokens) {
        return None;
    }
    let mut item: Item = syn::parse2(tokens.clone()).ok()?;
    let mut parens = Parens::default();
    parens.visit_item_mut(&mut item);
    parens.made.then(|| item.to_token_stream())
}

impl Marker<'_> {
    fn prefix(a: &mut syn::Attribute, mark: &str) {
        let seg = syn::PathSegment::from(Ident::new(mark, Span::call_site()));
        match &mut a.meta {
            syn::Meta::Path(p) => p.segments.insert(0, seg),
            syn::Meta::List(l) => l.path.segments.insert(0, seg),
            syn::Meta::NameValue(nv) => nv.path.segments.insert(0, seg),
        }
    }
}

impl VisitMut for Marker<'_> {
    fn visit_type_mut(&mut self, ty: &mut syn::Type) {
        syn::visit_mut::visit_type_mut(self, ty);
        self.grouped |= paren_type(ty);
    }

    fn visit_expr_mut(&mut self, e: &mut syn::Expr) {
        syn::visit_mut::visit_expr_mut(self, e);
        self.grouped |= paren_operands(e);
    }

    fn visit_attribute_mut(&mut self, a: &mut syn::Attribute) {
        if a.path().is_ident("cfg") {
            let mark: syn::Path = Ident::new(CUT_CFG, Span::call_site()).into();
            match &mut a.meta {
                syn::Meta::Path(p) => *p = mark,
                syn::Meta::List(l) => l.path = mark,
                syn::Meta::NameValue(nv) => nv.path = mark,
            }
            self.found.cfg = true;
        } else if !self.keep_docs && is_doc_string(a) {
            Self::prefix(a, CUT_DOC);
            self.found.doc = true;
        } else if self.owned.owns(a) {
            Self::prefix(a, CUT_OWN);
            self.found.own = true;
        }
    }
}

/// The cfg-evaluated item, parsed once, with its attributes marked, and the
/// tokens it prints.
pub(crate) struct Prepared {
    item: Item,
    /// The tokens of `item` (or the tokens it was parsed from, if nothing is
    /// marked), with the marks.
    printed: TokenStream,
    found: Found,
}

/// Marks the attributes of `item` and prints it. `original` are the tokens
/// that `item` was parsed from, used instead of the printed tree when nothing is
/// marked and no group without delimiters was made a parenthesized type or expression.
pub(crate) fn prepare(
    mut item: Item,
    original: Option<TokenStream>,
    opts: &Options,
    owned: &OwnedAttrs,
) -> Prepared {
    let mut marker = Marker {
        keep_docs: opts.docs,
        owned,
        found: Found::default(),
        grouped: false,
    };
    marker.visit_item_mut(&mut item);
    let (found, grouped) = (marker.found, marker.grouped);
    let printed = match original {
        Some(tokens) if !found.any() && !grouped => tokens,
        _ => item.to_token_stream(),
    };
    Prepared {
        item,
        printed,
        found,
    }
}

/// What one pass over a token stream does (see [`run`]).
#[derive(Clone, Copy)]
struct Pass {
    /// The marks (`CFG`, `DOC`, `OWN`) whose attributes are dropped. A mark that is
    /// not dropped is taken off the attribute it stands on.
    cut: u8,
    /// Look for marked attributes at all (the item has some).
    watch: bool,
    /// Escape every `$` as `$__dollar`.
    escape: bool,
    /// Rewrite path-leading `crate::` as `$crate::`.
    krate: bool,
}

impl Pass {
    /// Only the attributes.
    fn attributes(cut: u8, found: Found) -> Pass {
        Pass {
            cut,
            watch: found.any(),
            escape: false,
            krate: false,
        }
    }

    fn is_identity(self) -> bool {
        !self.watch && !self.escape && !self.krate
    }
}

/// The result of a [`run`] besides the tokens.
#[derive(Default)]
struct Counts {
    /// A `$` was escaped.
    dollar: bool,
    /// Tokens of the result; a group counts its two delimiters and its contents.
    tokens: usize,
}

fn mark_of(id: &Ident) -> Option<u8> {
    if id == CUT_CFG {
        Some(CFG)
    } else if id == CUT_DOC {
        Some(DOC)
    } else if id == CUT_OWN {
        Some(OWN)
    } else {
        None
    }
}

/// The end of the marked attribute that starts at `tts[i]` (`#`), if it is one
/// that `p` drops. Otherwise, if it is a marked attribute that is kept, pushes it
/// to `out` without its mark and returns the index after it. `None` when the
/// tokens at `i` are not a marked attribute (the caller goes on as usual).
fn marked_attribute(
    tts: &[TokenTree],
    i: usize,
    p: &Pass,
    c: &mut Counts,
    out: &mut Vec<TokenTree>,
) -> Option<usize> {
    let mut j = i + 1;
    let bang = matches!(tts.get(j), Some(TokenTree::Punct(b)) if b.as_char() == '!');
    if bang {
        j += 1;
    }
    let g = match tts.get(j) {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket => g,
        _ => return None,
    };
    let inner: Vec<TokenTree> = g.stream().into_iter().collect();
    let mark = match inner.first() {
        Some(TokenTree::Ident(id)) => mark_of(id)?,
        _ => return None,
    };
    if p.cut & mark != 0 {
        return Some(j + 1);
    }
    // Kept: `#[MARK::path ..]` is `#[path ..]` again. (A `#[cfg]` is always cut.)
    let rest: TokenStream = inner.into_iter().skip(3).collect();
    out.push(tts[i].clone());
    c.tokens += 1;
    if bang {
        out.push(tts[i + 1].clone());
        c.tokens += 1;
    }
    let mut ng = Group::new(Delimiter::Bracket, run(rest, p, c, false));
    ng.set_span(g.span());
    out.push(TokenTree::Group(ng));
    c.tokens += 2;
    Some(j + 1)
}

/// One pass over `ts`, which does what `p` says at once: drops and restores the
/// marked attributes, escapes `$` and rewrites `crate::`, and counts the tokens
/// it produces, in place of three separate passes.
///
/// `$` is escaped as `$__dollar` (the payload is un-escaped by the trampoline at
/// each hop).
///
/// `crate::` as the start of a path is rewritten as `$crate::`, so paths in the
/// payload and META keep referring to the defining crate when the macro is
/// expanded in another crate. `crate` in `pub(crate)` and in `pub(in crate::m)` is
/// left alone: there it is the visibility's own syntax, which takes no `$crate`.
/// That is the `in` that opens the parentheses after `pub`; any other `in`
/// (`for x in crate::ARR {}`) is followed by an ordinary path, which is rewritten.
/// An escaped `$crate` (`$ __dollar crate`) is left alone as well: the
/// previous token of the input is read, so the decision is that of the two passes
/// (escape, then rewrite) that this replaces.
///
/// `in_pub_paren`: `ts` is the inside of the parentheses that follow `pub`.
fn run(ts: TokenStream, p: &Pass, c: &mut Counts, in_pub_paren: bool) -> TokenStream {
    let tts: Vec<TokenTree> = ts.into_iter().collect();
    let mut out: Vec<TokenTree> = Vec::with_capacity(tts.len() + 4);
    let mut i = 0;
    while i < tts.len() {
        let tt = &tts[i];
        let prev = i.checked_sub(1).and_then(|j| tts.get(j));
        match tt {
            TokenTree::Punct(pt) if p.watch && pt.as_char() == '#' => {
                if let Some(next) = marked_attribute(&tts, i, p, c, &mut out) {
                    i = next;
                    continue;
                }
                out.push(tt.clone());
                c.tokens += 1;
            }
            TokenTree::Punct(pt) if p.escape && pt.as_char() == '$' => {
                c.dollar = true;
                out.push(tt.clone());
                out.push(TokenTree::Ident(Ident::new("__dollar", Span::call_site())));
                c.tokens += 2;
            }
            TokenTree::Ident(id) if p.krate && id == "crate" => {
                let next_is_path = matches!(
                    (tts.get(i + 1), tts.get(i + 2)),
                    (Some(TokenTree::Punct(a)), Some(TokenTree::Punct(b)))
                        if a.as_char() == ':' && a.spacing() == Spacing::Joint && b.as_char() == ':'
                );
                let prev2 = i.checked_sub(2).and_then(|j| tts.get(j));
                let after_in_or_sep = match prev {
                    // `pub(in crate::m)`: the `in` is the first token inside the
                    // parentheses of `pub`. And an escaped `$crate` (`$ __dollar
                    // crate`).
                    Some(TokenTree::Ident(q)) => {
                        (q == "in" && in_pub_paren && i == 1) || q == "__dollar"
                    }
                    // `a::crate` (a path separator), but not `x: crate::T`.
                    Some(TokenTree::Punct(q)) if q.as_char() == ':' => matches!(
                        prev2,
                        Some(TokenTree::Punct(r)) if r.as_char() == ':' && r.spacing() == Spacing::Joint
                    ),
                    // `$crate`, and the `$` that `escape` puts in front of `__dollar`.
                    Some(TokenTree::Punct(q)) => q.as_char() == '$',
                    _ => false,
                };
                if next_is_path && !after_in_or_sep {
                    let mut dollar = Punct::new('$', Spacing::Alone);
                    dollar.set_span(id.span());
                    out.push(TokenTree::Punct(dollar));
                    c.tokens += 1;
                }
                out.push(tt.clone());
                c.tokens += 1;
            }
            TokenTree::Group(g) => {
                let after_pub = matches!(prev, Some(TokenTree::Ident(q)) if q == "pub");
                let pub_paren = after_pub && g.delimiter() == Delimiter::Parenthesis;
                let mut ng = Group::new(g.delimiter(), run(g.stream(), p, c, pub_paren));
                ng.set_span(g.span());
                out.push(TokenTree::Group(ng));
                c.tokens += 2;
            }
            t => {
                out.push(t.clone());
                c.tokens += 1;
            }
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// `run` with the tokens counted, and the stream itself when the pass changes
/// nothing.
fn apply(ts: &TokenStream, p: &Pass) -> (TokenStream, Counts) {
    let mut c = Counts::default();
    if p.is_identity() {
        return (ts.clone(), c);
    }
    let out = run(ts.clone(), p, &mut c, false);
    (out, c)
}

/// `run` over a copy of `ts`, even if the pass changes nothing: the tokens are made
/// again. A stream the compiler handed to the macro is a handle to its own tokens, in
/// which a doc comment is still the one token the lexer made, and an old compiler
/// (1.59) prints it as `///` where it prints what `syn` writes as `#[doc = ".."]`.
/// The copies that go to the checks and to the compiler are made again, as they
/// always were, so that they look the same on every compiler.
fn rebuilt(ts: &TokenStream, p: &Pass) -> TokenStream {
    run(ts.clone(), p, &mut Counts::default(), false)
}

/// The item as rustc compiles it: without the `#[cfg]`s and the owned attributes.
fn compiled(prep: &Prepared) -> TokenStream {
    rebuilt(&prep.printed, &Pass::attributes(CFG | OWN, prep.found))
}

/// The item that callbacks and checks get: without the `#[cfg]`s and the string
/// docs (unless `docs = true`), with the owned attributes.
fn plain(prep: &Prepared) -> TokenStream {
    rebuilt(&prep.printed, &Pass::attributes(CFG | DOC, prep.found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use template_quote::quote;

    /// `$` escaped as `$__dollar`, on its own (the passes of the code are one).
    fn escape_dollar(ts: TokenStream, found: &mut bool) -> TokenStream {
        let pass = Pass {
            cut: 0,
            watch: false,
            escape: true,
            krate: false,
        };
        let (out, counts) = apply(&ts, &pass);
        *found |= counts.dollar;
        out
    }

    /// `crate::` rewritten as `$crate::`, on its own.
    fn crate_to_dollar_crate(ts: TokenStream) -> TokenStream {
        let pass = Pass {
            cut: 0,
            watch: false,
            escape: false,
            krate: true,
        };
        apply(&ts, &pass).0
    }

    /// The item without its string docs, as the payload has it.
    fn strip_docs(item: Item) -> Result<TokenStream> {
        Ok(plain(&prepare(
            item,
            None,
            &Options::default(),
            &OwnedAttrs::new(),
        )))
    }

    /// The item without its true `#[cfg]`s, as rustc compiles it (no owned names).
    pub(super) fn strip_true_cfgs(item: Item) -> Result<(Item, TokenStream)> {
        let tokens = compiled(&prepare(
            item,
            None,
            &Options::default(),
            &OwnedAttrs::new(),
        ));
        Ok((syn::parse2(tokens.clone())?, tokens))
    }

    pub(super) fn squash(ts: impl ToTokens) -> String {
        ts.to_token_stream()
            .to_string()
            .split_whitespace()
            .collect()
    }

    /// Number of tokens in `ts`; a group counts its two delimiters and its contents.
    /// (The passes of `run` count the tokens they produce; this is the reference of the tests.)
    pub(super) fn token_count(ts: &TokenStream) -> usize {
        ts.clone()
            .into_iter()
            .map(|tt| match tt {
                TokenTree::Group(g) => 2 + token_count(&g.stream()),
                _ => 1,
            })
            .sum()
    }

    fn dc(ts: TokenStream) -> String {
        squash(crate_to_dollar_crate(ts))
    }

    #[test]
    fn escape_dollar_sets_the_flag_and_escapes_every_dollar() {
        let mut found = false;
        let out = escape_dollar(quote! { a $ b $ c }, &mut found);
        assert!(found);
        assert_eq!(squash(out), "a$__dollarb$__dollarc");
    }

    #[test]
    fn escape_dollar_recurses_into_nested_groups() {
        let mut found = false;
        let out = escape_dollar(quote! { f($x, [{ $y }]) }, &mut found);
        assert!(found);
        assert_eq!(squash(out), "f($__dollarx,[{$__dollary}])");
    }

    #[test]
    fn escape_dollar_keeps_delimiters_and_leaves_dollar_free_input_alone() {
        let mut found = false;
        let input = quote! { fn f(a: u8) -> [u8; 2] { (1, 2) } };
        let out = escape_dollar(input.clone(), &mut found);
        assert!(!found);
        assert_eq!(squash(&out), squash(&input));
        let delims: Vec<Delimiter> = out
            .into_iter()
            .filter_map(|t| {
                if let TokenTree::Group(g) = t {
                    Some(g.delimiter())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            delims,
            [Delimiter::Parenthesis, Delimiter::Bracket, Delimiter::Brace]
        );
    }

    #[test]
    fn escape_dollar_never_clears_the_flag() {
        let mut found = true;
        escape_dollar(quote! { a b }, &mut found);
        assert!(found);
        let mut found = false;
        escape_dollar(TokenStream::new(), &mut found);
        assert!(!found);
    }

    #[test]
    fn rewrites_path_leading_crate() {
        assert_eq!(dc(quote! { crate::x }), "$crate::x");
        assert_eq!(dc(quote! { crate::a::b::c() }), "$crate::a::b::c()");
        assert_eq!(dc(quote! { struct S(crate::T); }), "structS($crate::T);");
        assert_eq!(
            dc(quote! { <crate::T as crate::Tr>::X }),
            "<$crate::Tas$crate::Tr>::X"
        );
        assert_eq!(dc(quote! { &crate::T }), "&$crate::T");
    }

    #[test]
    fn inserted_dollar_is_a_lone_punct_with_the_span_of_crate() {
        let out = crate_to_dollar_crate(quote! { crate::x });
        let tts: Vec<TokenTree> = out.into_iter().collect();
        match (&tts[0], &tts[1]) {
            (TokenTree::Punct(d), TokenTree::Ident(c)) => {
                assert_eq!(d.as_char(), '$');
                assert_eq!(d.spacing(), Spacing::Alone);
                assert_eq!(c.to_string(), "crate");
            }
            other => panic!("{:?}", other),
        }
    }

    #[test]
    fn rewrites_inside_nested_groups() {
        assert_eq!(
            dc(quote! { f(crate::a, [crate::b], { crate::c }) }),
            "f($crate::a,[$crate::b],{$crate::c})"
        );
    }

    #[test]
    fn keeps_pub_crate_and_pub_in_crate() {
        assert_eq!(dc(quote! { pub(crate) struct S; }), "pub(crate)structS;");
        assert_eq!(
            dc(quote! { pub(in crate::m) struct S; }),
            "pub(incrate::m)structS;"
        );
        assert_eq!(
            dc(quote! { pub(in crate) fn f() {} }),
            "pub(incrate)fnf(){}"
        );
        // A bare `crate` that is not followed by `::`.
        assert_eq!(dc(quote! { use crate; }), "usecrate;");
        assert_eq!(dc(quote! { a.crate }), "a.crate");
        // Also inside other groups: a field, a module body.
        assert_eq!(
            dc(quote! { struct S(pub(in crate::m) u8, crate::T); }),
            "structS(pub(incrate::m)u8,$crate::T);"
        );
        assert_eq!(
            dc(quote! { mod m { pub(in crate::a::b) fn f(x: crate::T) {} } }),
            "modm{pub(incrate::a::b)fnf(x:$crate::T){}}"
        );
    }

    #[test]
    fn crate_after_an_ordinary_in_is_rewritten() {
        // Only the `in` of `pub(in ..)` is the visibility's.
        assert_eq!(dc(quote! { for x in crate::ARR {} }), "forxin$crate::ARR{}");
        assert_eq!(
            dc(quote! { const C: u8 = { let mut s = 0; for x in crate::ARR { s += x; } s }; }),
            "constC:u8={letmuts=0;forxin$crate::ARR{s+=x;}s};"
        );
        // `in` inside parentheses that do not follow `pub`.
        assert_eq!(dc(quote! { f(in crate::x) }), "f(in$crate::x)");
        assert_eq!(dc(quote! { not_pub(in crate::x) }), "not_pub(in$crate::x)");
        // `pub in crate::x` without the parentheses is not a visibility.
        assert_eq!(dc(quote! { pub in crate::x }), "pubin$crate::x");
        // Next to a visibility.
        assert_eq!(
            dc(quote! { pub(in crate::m) fn f() { for x in crate::ARR {} } }),
            "pub(incrate::m)fnf(){forxin$crate::ARR{}}"
        );
        assert_eq!(dc(quote! { pub(in a in crate::m) }), "pub(inain$crate::m)");
    }

    #[test]
    fn keeps_an_escaped_dollar_crate() {
        // `$crate` written by the user is escaped first (`$ __dollar crate`):
        // adding a `$` would unescape nothing and break the pair.
        let mut found = false;
        let escaped = escape_dollar(quote! { $crate::x }, &mut found);
        assert!(found);
        assert_eq!(squash(crate_to_dollar_crate(escaped)), "$__dollarcrate::x");
        // An unescaped `$ crate` is left alone as well.
        assert_eq!(dc(quote! { $crate::x }), "$crate::x");
        // Both side by side.
        let mut found = false;
        let both =
            crate_to_dollar_crate(escape_dollar(quote! { $crate::x + crate::y }, &mut found));
        assert_eq!(squash(both), "$__dollarcrate::x+$crate::y");
    }

    #[test]
    fn keeps_crate_after_a_path_separator_but_not_after_a_single_colon() {
        // `a::crate::b`: `crate` is a path segment after `::`.
        assert_eq!(dc(quote! { a::crate::b }), "a::crate::b");
        assert_eq!(dc(quote! { ::crate::b }), "::crate::b");
        // `x: crate::T` is a type ascription after a single colon.
        assert_eq!(dc(quote! { fn f(x: crate::T) {} }), "fnf(x:$crate::T){}");
        assert_eq!(
            dc(quote! { struct S { a: crate::T, b: Vec<crate::U> } }),
            "structS{a:$crate::T,b:Vec<$crate::U>}"
        );
        assert_eq!(dc(quote! { x: crate::T }), "x:$crate::T");
        // A first colon that is not joined to the second is not a `::`.
        let colon = |spacing| TokenTree::Punct(proc_macro2::Punct::new(':', spacing));
        let split: TokenStream = [
            TokenTree::Ident(Ident::new("crate", Span::call_site())),
            colon(Spacing::Alone),
            colon(Spacing::Alone),
            TokenTree::Ident(Ident::new("x", Span::call_site())),
        ]
        .into_iter()
        .collect();
        assert_eq!(squash(crate_to_dollar_crate(split)), "crate::x");
    }

    #[test]
    fn crate_to_dollar_crate_is_not_applied_twice_to_the_same_path() {
        let once = crate_to_dollar_crate(quote! { crate::x });
        assert_eq!(squash(crate_to_dollar_crate(once)), "$crate::x");
    }

    #[test]
    fn token_count_counts_leaves_and_both_delimiters() {
        assert_eq!(token_count(&TokenStream::new()), 0);
        assert_eq!(token_count(&quote! { a b c }), 3);
        // `a`, `(`..`)`, `b`: 1 + 2 + 1 + 1 for the group's contents.
        assert_eq!(token_count(&quote! { a (b) }), 4);
        assert_eq!(
            token_count(&quote! { f(a, [b], {}) }),
            1 + 2 + 1 + 1 + (2 + 1) + 1 + 2
        );
        // Punctuation counts one token each.
        assert_eq!(token_count(&quote! { a :: b }), 4);
    }

    #[test]
    fn string_docs_are_stripped_everywhere_but_in_macro_bodies() {
        let item: Item = syn::parse2(quote! {
            /// DOCMARK item
            #[doc = "DOCMARK explicit"]
            #[doc(hidden)]
            #[doc(alias = "other")]
            pub mod m {
                //! DOCMARK inner
                #![doc = "DOCMARK inner explicit"]
                #![doc(html_no_source)]
                /** DOCMARK block */
                pub struct S<#[doc = "DOCMARK generic"] T> {
                    /// DOCMARK field
                    pub x: T,
                }
                pub enum E {
                    /// DOCMARK variant
                    A(#[doc = "DOCMARK tuple field"] u8),
                }
                pub trait Tr {
                    /// DOCMARK method
                    #[doc(inline)]
                    fn f(&self) {
                        /// DOCMARK statement
                        let _ = 0;
                    }
                    /// DOCMARK assoc
                    type A;
                }
                macro_rules! k { () => { #[doc = "in a macro"] }; }
                k!(#[doc = "in a call"] x);
            }
        })
        .unwrap();
        let out = squash(strip_docs(item).unwrap());
        assert!(
            !out.contains("on a") && !out.contains("DOCMARK explicit"),
            "{}",
            out
        );
        assert!(
            !out.contains("inner doc") && !out.contains("block doc"),
            "{}",
            out
        );
        assert!(!out.contains("__announce_removed_attribute"), "{}", out);
        // Non-string `doc(..)` attributes stay, also the inner one.
        assert!(
            out.contains("#[doc(hidden)]#[doc(alias=\"other\")]pubmodm{#![doc(html_no_source)]"),
            "{}",
            out
        );
        assert!(out.contains("#[doc(inline)]fnf(&self)"), "{}", out);
        // Macro bodies are opaque.
        assert!(
            out.contains("macro_rules!k{()=>{#[doc=\"inamacro\"]};}k!(#[doc=\"inacall\"]x);"),
            "{}",
            out
        );
        // Nothing to strip: unchanged.
        let item: Item = syn::parse2(quote! { #[doc(hidden)] pub struct S; }).unwrap();
        assert_eq!(
            squash(strip_docs(item).unwrap()),
            "#[doc(hidden)]pubstructS;"
        );
    }

    #[test]
    fn true_cfgs_are_stripped_everywhere_but_in_macro_bodies() {
        let item: Item = syn::parse2(quote! {
            #[cfg(a)]
            #[derive(Clone)]
            pub struct S<#[cfg(b)] T> {
                #[cfg(c)]
                pub x: u8,
                pub y: [u8; { #[cfg(d)] 1 }],
            }
        })
        .unwrap();
        let (item, tokens) = strip_true_cfgs(item).unwrap();
        let out = squash(&tokens);
        assert!(
            !out.contains("cfg(a)") && !out.contains("cfg(b)"),
            "{}",
            out
        );
        assert!(
            !out.contains("cfg(c)") && !out.contains("cfg(d)"),
            "{}",
            out
        );
        assert!(
            out.contains("#[derive(Clone)]") && out.contains("pubx:u8"),
            "{}",
            out
        );
        assert!(!out.contains("__announce_removed_attribute"), "{}", out);
        assert_eq!(squash(&item), out);

        // Macro bodies are opaque; an item without `cfg` is returned as it is.
        let item: Item = syn::parse2(quote! {
            #[cfg(a)]
            mod m { #![cfg(w)] m!(#[cfg(z)] x); }
        })
        .unwrap();
        let (_, tokens) = strip_true_cfgs(item).unwrap();
        let out = squash(&tokens);
        assert!(
            out.contains("m!(#[cfg(z)]x)") && !out.contains("cfg(a)") && !out.contains("cfg(w)"),
            "{}",
            out
        );
    }

    // ---- the passes over the tokens -----------------------------------------

    /// Both rewrites of the payload in one pass.
    fn fused(ts: TokenStream) -> (TokenStream, Counts) {
        let pass = Pass {
            cut: 0,
            watch: false,
            escape: true,
            krate: true,
        };
        apply(&ts, &pass)
    }

    const PAYLOADS: &[&str] = &[
        "pub struct S { pub a: crate::T, pub b: Vec<crate::U> }",
        "pub(crate) struct S(pub(in crate::m) u8, crate::T);",
        "pub fn f(x: crate::T) { for y in crate::ARR { let _ = $x; } }",
        "mod m { macro_rules! k { ($($x:expr),*) => { 0 $(+ $x)* }; } pub fn f() -> u8 { k!(crate::A) } }",
        "const C: u8 = $crate::N + crate::M + a::crate::b + ::crate::c;",
        "struct S { x: $crate::T, y: $ crate::U, z: crate::V }",
        "fn f(a: crate::A) -> crate::B where crate::C: crate::D { crate::g() }",
        "use crate; struct S(pub in crate::x);",
        "trait Tr { fn f(&self) -> crate::T; const N: usize = $crate::K; }",
        "a $ b $ crate :: c",
        "",
    ];

    #[test]
    fn the_fused_pass_equals_the_two_it_replaces() {
        for src in PAYLOADS {
            let ts: TokenStream = src.parse().unwrap();
            let mut found = false;
            let chained = crate_to_dollar_crate(escape_dollar(ts.clone(), &mut found));
            let (both, counts) = fused(ts);
            assert_eq!(squash(&both), squash(&chained), "{}", src);
            assert_eq!(counts.dollar, found, "{}", src);
        }
    }

    #[test]
    fn the_pass_counts_the_tokens_it_produces() {
        for src in PAYLOADS {
            let (out, counts) = fused(src.parse().unwrap());
            assert_eq!(counts.tokens, token_count(&out), "{}", src);
        }
        // The meta stream: only the rewrite of `crate::`.
        let pass = Pass {
            cut: 0,
            watch: false,
            escape: false,
            krate: true,
        };
        let (out, counts) = apply(&quote! { a::check(crate::x), b }, &pass);
        assert_eq!(squash(&out), "a::check($crate::x),b");
        assert_eq!(counts.tokens, token_count(&out));
        assert!(!counts.dollar);
    }

    #[test]
    fn a_pass_that_changes_nothing_is_the_stream_itself() {
        let pass = Pass::attributes(CFG | DOC, Found::default());
        assert!(pass.is_identity());
        let ts = quote! { struct S; };
        let (out, counts) = apply(&ts, &pass);
        assert_eq!(squash(&out), squash(&ts));
        assert_eq!(counts.tokens, 0);
    }

    pub(super) fn prepared(
        src: TokenStream,
        opts: &str,
        owned: &[&str],
    ) -> (Prepared, Options, OwnedAttrs) {
        let opts: Options = syn::parse2(opts.parse().unwrap()).unwrap();
        let owned = OwnedAttrs::from_strs(owned);
        let item: Item = syn::parse2(src).unwrap();
        (prepare(item, None, &opts, &owned), opts, owned)
    }

    #[test]
    fn marks_decide_what_each_copy_loses() {
        let item = quote! {
            /// docs
            #[cfg(a)]
            #[my_lib(item)]
            pub struct S {
                #[cfg(b)] #[doc = "field"] #[my_lib(skip)] #[other] pub a: u8,
            }
        };
        let (prep, _, _) = prepared(item.clone(), "", &["my_lib"]);
        assert!(prep.found.cfg && prep.found.doc && prep.found.own);
        // The payload: no cfg, no docs; the owned attributes and the others stay.
        let payload = squash(plain(&prep));
        assert_eq!(
            payload,
            "#[my_lib(item)]pubstructS{#[my_lib(skip)]#[other]puba:u8,}"
        );
        // What rustc compiles: no cfg, no owned; the docs stay, as written.
        let compiled = squash(compiled(&prep));
        assert_eq!(
            compiled,
            "#[doc=\"docs\"]pubstructS{#[doc=\"field\"]#[other]puba:u8,}"
        );
        // A mark never reaches a copy.
        for out in [&payload, &compiled] {
            assert!(!out.contains("__announce_cut"), "{}", out);
        }
        // `docs = true`: the payload keeps them.
        let (prep, _, _) = prepared(item, "docs = true", &["my_lib"]);
        assert!(!prep.found.doc);
        assert_eq!(
            squash(plain(&prep)),
            "#[doc=\"docs\"]#[my_lib(item)]pubstructS{#[doc=\"field\"]#[my_lib(skip)]#[other]puba:u8,}"
        );
    }

    #[test]
    fn marks_are_not_made_inside_macros_or_for_other_attributes() {
        let (prep, _, _) = prepared(
            quote! {
                #[doc(hidden)]
                pub mod m {
                    #![doc(html_no_source)]
                    k!(#[cfg(z)] #[doc = "in a call"] #[my_lib] x);
                    macro_rules! k { () => { #[doc = "in a macro"] }; }
                    #[cfg_attr(a, derive(Clone))]
                    pub struct T;
                }
            },
            "",
            &["my_lib"],
        );
        assert!(!prep.found.any());
        let out = squash(plain(&prep));
        assert!(
            out.contains("k!(#[cfg(z)]#[doc=\"inacall\"]#[my_lib]x);"),
            "{}",
            out
        );
        assert!(out.contains("#[doc=\"inamacro\"]"), "{}", out);
        assert!(
            out.contains("#[doc(hidden)]") && out.contains("#![doc(html_no_source)]"),
            "{}",
            out
        );
        assert!(out.contains("#[cfg_attr(a,derive(Clone))]"), "{}", out);
    }

    /// The tokens without spaces, with a group without delimiters between `«` and `»`.
    fn marked(t: &TokenStream) -> String {
        t.clone()
            .into_iter()
            .map(|t| match t {
                TokenTree::Group(g) => {
                    let (open, close) = match g.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::None => ("«", "»"),
                    };
                    format!("{}{}{}", open, marked(&g.stream()), close)
                }
                t => t.to_string().split_whitespace().collect(),
            })
            .collect()
    }

    /// The tokens of `template`, where the identifier `G0` (`G1`, ..) is the group without
    /// delimiters (as a `macro_rules!` fragment is) of the tokens `groups[0]` (`groups[1]`, ..),
    /// which can name the later ones.
    fn fragments(template: &str, groups: &[&str]) -> TokenStream {
        fn subst(ts: TokenStream, groups: &[&str]) -> TokenStream {
            ts.into_iter()
                .map(|t| match t {
                    TokenTree::Ident(i) => {
                        let n = i.to_string();
                        match n.strip_prefix('G').and_then(|d| d.parse::<usize>().ok()) {
                            Some(k) => TokenTree::Group(Group::new(
                                Delimiter::None,
                                subst(groups[k].parse().unwrap(), groups),
                            )),
                            None => TokenTree::Ident(i),
                        }
                    }
                    TokenTree::Group(g) => {
                        TokenTree::Group(Group::new(g.delimiter(), subst(g.stream(), groups)))
                    }
                    t => t,
                })
                .collect()
        }
        subst(template.parse().unwrap(), groups)
    }

    /// The tokens that the copies are made from for the item `template` (see [`fragments`]),
    /// printed as `marked` does.
    fn copy_of(template: &str, groups: &[&str]) -> String {
        let tokens = fragments(template, groups);
        let item: Item = syn::parse2(tokens.clone()).unwrap();
        let (opts, owned) = (Options::default(), OwnedAttrs::new());
        let prep = prepare(item, Some(tokens), &opts, &owned);
        marked(&prep.printed)
    }

    #[test]
    fn a_trait_object_in_a_group_is_a_parenthesized_type_in_the_copies() {
        // `&'static $t` with `$t` = `dyn A + B`: rustc reads the group as parentheses, but not
        // one that a macro emits again.
        let tokens = fragments("pub type T = &'static G0;", &["dyn A + B"]);
        let item: Item = syn::parse2(tokens.clone()).unwrap();
        let (opts, owned) = (Options::default(), OwnedAttrs::new());
        let prep = prepare(item, Some(tokens), &opts, &owned);
        for copy in [&prep.printed, &plain(&prep), &compiled(&prep)] {
            assert_eq!(marked(copy), "pubtypeT=&'static(dynA+B);");
        }
        // A trait object of one bound as well (rustc does not report parentheses around any),
        // and an `impl` type with several bounds, not one with one.
        let cases: [(&str, &[&str], &str); 5] = [
            ("pub type T = &'static G0;", &["dyn A"], "&'static(dynA)"),
            ("pub type T = Vec<G0>;", &["impl A + B"], "Vec<(implA+B)>"),
            ("pub type T = Vec<G0>;", &["impl A"], "Vec<«implA»>"),
            ("pub type T = Box<G0>;", &["dyn A + B"], "Box<(dynA+B)>"),
            // A group in a group: the inner one has the `+`, the outer one stays.
            (
                "pub type T = Option<G0>;",
                &["&'static G1", "dyn A + B"],
                "Option<«&'static(dynA+B)»>",
            ),
        ];
        for (template, groups, text) in cases {
            assert_eq!(
                copy_of(template, groups),
                format!("pubtypeT={};", text),
                "{}",
                template
            );
        }
    }

    #[test]
    fn the_other_types_in_a_group_stay_as_they_were() {
        // Parentheses around them are not needed, and `unused_parens` reports them: a field of
        // type `(u8)`, `Option<(u8)>`. The copy is made from the tokens the item was parsed from.
        for (template, group, text) in [
            ("pub struct S<'a> { pub a: G0 }", "u8", "«u8»"),
            ("pub struct S<'a> { pub a: G0 }", "Vec<u8>", "«Vec<u8>»"),
            ("pub struct S<'a> { pub a: &'a G0 }", "u8", "&'a«u8»"),
            (
                "pub struct S<'a> { pub a: Option<G0> }",
                "u8",
                "Option<«u8»>",
            ),
            ("pub struct S<'a> { pub a: [G0; 2] }", "u8", "[«u8»;2]"),
            (
                "pub struct S<'a> { pub a: G0 }",
                "Box<dyn A + B>",
                "«Box<dynA+B>»",
            ),
            ("pub struct S<'a> { pub a: G0 }", "(u8, u16)", "«(u8,u16)»"),
            (
                "pub struct S<'a> { pub a: G0 }",
                "fn(u8) -> u8",
                "«fn(u8)->u8»",
            ),
        ] {
            let tokens = fragments(template, &[group]);
            let item: Item = syn::parse2(tokens.clone()).unwrap();
            let (opts, owned) = (Options::default(), OwnedAttrs::new());
            let prep = prepare(item, Some(tokens.clone()), &opts, &owned);
            assert_eq!(marked(&prep.printed), marked(&tokens));
            assert!(marked(&prep.printed).contains(text), "{}", text);
        }
    }

    #[test]
    fn a_group_that_is_an_operand_is_parenthesized_in_the_copies() {
        // `$e * 3` with `$e` = `1 + 2`: the group is the operand of an operator, and the
        // expression binds looser than the operator.
        for (init, group, text) in [
            ("G0 * 3", "1 + 2", "(1+2)*3"),
            ("3 * G0", "1 + 2", "3*(1+2)"),
            ("G0 as u8", "a + b", "(a+b)asu8"),
            ("-G0", "a + b", "-(a+b)"),
            ("!G0", "a || b", "!(a||b)"),
            ("&G0", "a + b", "&(a+b)"),
            ("G0.len()", "a + b", "(a+b).len()"),
            ("G0.f", "a + b", "(a+b).f"),
            ("G0[0]", "a + b", "(a+b)[0]"),
            ("G0?", "a + b", "(a+b)?"),
            ("G0(1)", "a + b", "(a+b)(1)"),
            ("G0..c", "a + b", "(a+b)..c"),
            ("c..G0", "a + b", "c..(a+b)"),
            ("G0 + 1", "a = b", "(a=b)+1"),
            // The group of a group of such an expression.
            ("G0 * 3", "G1", "(«1+2»)*3"),
        ] {
            let template = format!("pub const X: u8 = {};", init);
            let copy = copy_of(&template, &[group, "1 + 2"]);
            if group == "G1" {
                // `(«1+2»)`: the outer group is the operand, and it holds a group.
                assert_eq!(copy, "pubconstX:u8=(«1+2»)*3;");
            } else {
                assert_eq!(copy, format!("pubconstX:u8={};", text), "{}", init);
            }
        }
        // An expression that cannot bind looser than the operator stays a group.
        for (group, text) in [
            ("2", "«2»+1"),
            ("a", "«a»+1"),
            ("a::b", "«a::b»+1"),
            ("a.b()", "«a.b()»+1"),
            ("f(x)", "«f(x)»+1"),
            ("a.b", "«a.b»+1"),
            ("a[0]", "«a[0]»+1"),
            ("m!(x)", "«m!(x)»+1"),
            ("if a { 1 } else { 2 }", "«ifa{1}else{2}»+1"),
            ("x?", "«x?»+1"),
            ("(a + b)", "«(a+b)»+1"),
        ] {
            assert_eq!(
                copy_of("pub const X: u8 = G0 + 1;", &[group]),
                format!("pubconstX:u8={};", text)
            );
        }
    }

    #[test]
    fn a_group_that_is_not_an_operand_stays_a_group() {
        // Parentheses there are reported by `unused_parens`: an initializer, the length of an
        // array, an element, a block with the value, a `let` and a `return`.
        for (template, group, text) in [
            ("pub const X: u8 = G0;", "1 + 2", "pubconstX:u8=«1+2»;"),
            (
                "pub static X: [u8; G0] = [0, 1];",
                "2",
                "pubstaticX:[u8;«2»]=[0,1];",
            ),
            (
                "pub static X: [u8; G0] = [0, 1, 2];",
                "1 + 2",
                "pubstaticX:[u8;«1+2»]=[0,1,2];",
            ),
            (
                "pub static X: [u8; 2] = [0; G0];",
                "1 + 1",
                "pubstaticX:[u8;2]=[0;«1+1»];",
            ),
            (
                "pub static X: [u8; 2] = [G0, 1];",
                "1 + 1",
                "pubstaticX:[u8;2]=[«1+1»,1];",
            ),
            ("pub fn f() -> u8 { G0 }", "1 + 2", "pubfnf()->u8{«1+2»}"),
            (
                "pub fn f() -> u8 { let x = G0; x }",
                "1 + 2",
                "pubfnf()->u8{letx=«1+2»;x}",
            ),
            (
                "pub fn f() -> u8 { return G0; }",
                "1 + 2",
                "pubfnf()->u8{return«1+2»;}",
            ),
            (
                "pub fn f() -> u8 { g(G0) }",
                "1 + 2",
                "pubfnf()->u8{g(«1+2»)}",
            ),
        ] {
            assert_eq!(copy_of(template, &[group]), text, "{}", template);
        }
    }

    #[test]
    fn the_copies_are_the_tokens_the_item_was_parsed_from_unless_a_group_was_changed() {
        // A visibility in a group: as it was.
        let tokens = fragments("G0 struct S;", &["pub"]);
        let item: Item = syn::parse2(tokens.clone()).unwrap();
        let (opts, owned) = (Options::default(), OwnedAttrs::new());
        let prep = prepare(item, Some(tokens.clone()), &opts, &owned);
        assert_eq!(marked(&prep.printed), marked(&tokens));
        // The value of an attribute is not an expression to parenthesize.
        let tokens = fragments("#[doc = G0] pub struct S;", &["\"x\""]);
        let item: Item = syn::parse2(tokens.clone()).unwrap();
        let prep = prepare(item, Some(tokens), &opts, &owned);
        assert!(squash(&prep.printed).contains("=\"x\""), "{}", prep.printed);
    }

    /// [`parenthesized`] on the item `template` (see [`fragments`]), printed as `marked` does.
    fn parenthesized_of(template: &str, groups: &[&str]) -> Option<String> {
        parenthesized(&fragments(template, groups)).map(|t| marked(&t))
    }

    #[test]
    fn parenthesized_makes_the_parentheses_that_the_copies_have() {
        // The same rule as the copies of the callbacks (`paren_type`, `paren_operands`): where a
        // copy has parentheses for a group, so does the item, and where it has none, there is
        // no result and the caller keeps its tokens.
        for (template, groups, text) in [
            (
                "pub type T = &'static G0;",
                &["dyn A + B"][..],
                "&'static(dynA+B)",
            ),
            (
                "pub type T = Option<G0>;",
                &["impl A + B"],
                "Option<(implA+B)>",
            ),
            (
                "pub type T = &'static G0;",
                &["G1", "dyn A + B"],
                "&'static«(dynA+B)»",
            ),
            ("pub type T = [u8; G0 * 3];", &["1 + 2"], "[u8;(1+2)*3]"),
            ("pub type T = [u8; 3 * G0];", &["1 + 2"], "[u8;3*(1+2)]"),
            ("pub const X: u8 = G0 as u8;", &["a + b"], "u8=(a+b)asu8"),
            ("pub const X: u8 = G0..c;", &["a + b"], "u8=(a+b)..c"),
            (
                "pub struct S { pub a: [u8; G0 * 3] }",
                &["1 + 2"],
                "[u8;(1+2)*3]",
            ),
        ] {
            let made = parenthesized_of(template, groups).expect(template);
            assert!(made.contains(text), "{}: {}", template, made);
            // What the copy that a callback gets has: nothing else is made.
            assert_eq!(made, copy_of(template, groups), "{}", template);
        }
        // The group of a group: the inner one is made parentheses (it is the trait object), and
        // the outer one, which holds parentheses now, stays a group.
    }

    #[test]
    fn parenthesized_is_none_where_nothing_is_to_be_made() {
        // No group at all, and a group of what needs no parentheses (the others stay groups).
        assert!(parenthesized_of("pub type T = &'static (dyn A + B);", &[]).is_none());
        assert!(parenthesized_of("pub struct S { pub a: u8 }", &[]).is_none());
        for (template, group) in [
            ("pub struct S { pub a: G0 }", "u8"),
            ("pub struct S { pub a: Option<G0> }", "Vec<u8>"),
            ("pub struct S { pub a: G0 }", "Box<dyn A + B>"),
            ("pub struct S { pub a: [u8; G0] }", "1 + 2"),
            ("pub const X: u8 = G0;", "1 + 2"),
            ("pub const X: u8 = G0 * 3;", "2"),
            ("pub const X: u8 = G0 * 3;", "a.b()"),
            ("G0 struct S;", "pub"),
        ] {
            assert!(
                parenthesized_of(template, &[group]).is_none(),
                "{} with {}",
                template,
                group
            );
        }
        // A group in a macro call, or in the arguments of an attribute, is not parsed.
        assert!(parenthesized_of("pub type T = m!(&'static G0);", &["dyn A + B"]).is_none());
        assert!(parenthesized_of("#[a(G0)] pub struct S;", &["dyn A + B"]).is_none());
        assert!(parenthesized_of("#[doc = G0] pub struct S;", &["1 + 2"]).is_none());
        // Tokens that are not an item (the capture derive reports it) are left alone.
        assert!(parenthesized_of("pub type T = &'static G0 +;", &["dyn A + B"]).is_none());
        assert!(parenthesized_of("G0", &["dyn A + B"]).is_none());
    }

    #[test]
    fn parenthesized_leaves_the_attributes_as_they_are() {
        // Nothing is marked or dropped: the `cfg`, the doc and an attribute of a check stay what
        // they were, for `finish` and the capture derive to treat.
        let made = parenthesized_of(
            "#[cfg(a)] #[doc = \"x\"] #[my_lib(skip)] #[derive(Clone)] pub struct S { #[doc = \"y\"] #[cfg(b)] pub a: &'static G0 }",
            &["dyn A + B"],
        )
        .unwrap();
        assert_eq!(
            made,
            "#[cfg(a)]#[doc=\"x\"]#[my_lib(skip)]#[derive(Clone)]pubstructS{#[doc=\"y\"]#[cfg(b)]puba:&'static(dynA+B)}"
        );
    }

    #[test]
    fn the_tokens_the_item_was_parsed_from_are_kept_when_nothing_is_marked() {
        let tokens = quote! { pub struct S { pub a: u8 } };
        let item: Item = syn::parse2(tokens.clone()).unwrap();
        let (opts, owned) = (Options::default(), OwnedAttrs::new());
        let prep = prepare(item.clone(), Some(tokens.clone()), &opts, &owned);
        assert!(!prep.found.any());
        assert_eq!(squash(&prep.printed), squash(&tokens));
        // With marks the tree is printed (the original has the attributes).
        let documented = quote! { /** x */ pub struct S; };
        let item: Item = syn::parse2(documented.clone()).unwrap();
        let prep = prepare(item, Some(documented), &opts, &owned);
        assert!(prep.found.doc);
        assert!(squash(&prep.printed).contains("__announce_cut_doc"));
        assert_eq!(squash(plain(&prep)), "pubstructS;");
    }
}
