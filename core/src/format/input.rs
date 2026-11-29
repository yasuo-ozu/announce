//! What a callback receives, [`Input`], and [`Gather`], the answer of [`Input::gather`].

use crate::format::{parse_format, Cont, ContList, Entry, Meta, OwnedAttrs};
use proc_macro2::{Ident, Span, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Path, Result, Token};
use template_quote::{quote, ToTokens};

/// What a callback receives: `@announce_format "2" (OPTIONS)? [LIST] ENTRY* REST`.
///
/// The format of these tokens is in the docs of [`announce::format`](crate::format).
/// [A real example](#a-real-example) below shows what a real chain gives.
///
/// # A real example
///
/// This is what a callback gets from a real chain, captured by the test
/// `tests/wire.rs`. The definitions, in `defs::wire` of `tests/src/lib.rs`
/// (`Meters` is private to the defining crate, so `Length` has a `repeater`):
///
/// ```ignore
/// ::announce::define_repeater!(crate::wire::__repeater);
///
/// /// A point.
/// #[announce(announce_test_derive::lib_check, meta = crate::info(1))]
/// pub struct Point {
///     /// The x coordinate.
///     #[my_lib(skip)]
///     pub x: u8,
///     pub y: u8,
/// }
///
/// #[announce(repeater = crate::wire::__repeater)]
/// pub struct Length(pub Meters);
/// ```
///
/// The chain, in another crate. `show!` is the callback; it prints its whole input:
///
/// ```ignore
/// use announce_tests::defs::wire as defs;
///
/// macro_rules! show {
///     ($($t:tt)*) => { stringify!($($t)*) };
/// }
///
/// let wire: &str = defs::Point! { (expr) [defs::Point!, defs::Length!, show!] some rest };
/// ```
///
/// `wire` is this text. The tokens are the ones received, in order. Only the
/// layout is added by hand, and the numbers that come from the random `id` (a different one for
/// each build) are replaced: the `id` by `ID`, the class of the trait in the type of the entry by
/// `C`, and the `KEY` by `KEY`. The test compares this block with what the chain gives, so it
/// cannot drift:
///
/// <!-- wire-example -->
/// ```text
/// @announce_format "2"
/// (expr)
/// [show!]
/// defs::Length! => [
///     type_leak(repeater = $crate::wire::__repeater, id = ID, context = 1,
///               referrer = ["type-leak-format-17" 2 (Meters) declared<>; ()],
///               types = [0 => <() as $crate::wire::__repeater::RepeaterC<(), KEY>>::Type])
/// ] {
///     pub struct Length(pub Meters);
/// }
/// defs::Point! => [
///     announce_test_derive::lib_check,
///     $crate::info(1),
///     attrs(my_lib)
/// ] {
///     pub struct Point {
///         #[my_lib(skip)]
///         pub x: u8,
///         pub y: u8,
///     }
/// }
/// some rest
/// ```
///
/// How the parts map to the fields of `Input`:
///
/// | Tokens | Field | Notes |
/// |---|---|---|
/// | `@announce_format "2"` | [`format`](Input::format) | The prefix, written by both hops. |
/// | `(expr)` | [`options`](Input::options) | From the call, forwarded by both hops. |
/// | `[show!]` | [`list`](Input::list) | Only the callback is left: `Point!` and `Length!` each dropped themselves. |
/// | `defs::Length! => [..] { .. }` | `entries[0]` | The newest entry, the last hop. Its `key` is as written in the call. |
/// | `defs::Point! => [..] { .. }` | `entries[1]` | The oldest entry. |
/// | `some rest` | [`rest`](Input::rest) | The caller's tokens, untouched. |
///
/// What is in the entries:
///
/// - `Length`: `type_leak(..)` is the table of the `repeater` ([`Entry::type_leak`]).
///   The item still says `Meters`, which only the defining crate can resolve;
///   the table is what a callback uses to write the type from anywhere
///   ([`Entry::item_resolved`]). `types` has the type that the copy writes for each entry of
///   `referrer` (the number `0` is its entry): the plain projection of the repeater module, with
///   `()` as the host here, as `Meters` needs no `Self`.
/// - `Point`: `announce_test_derive::lib_check` is the check, `$crate::info(1)` is
///   `meta = crate::info(1)` (`crate` became `$crate`, so that the path resolves where
///   the callback runs), and `attrs(my_lib)` lists the attribute names that the
///   check owns.
/// - The doc comments of `Point` are gone from the item, because the payload has
///   no docs unless `docs = true`. `#[my_lib(skip)]` is still there: the definer
///   removed it from the item it emitted, but the callback can read it.
///
/// # `self` and hygiene
///
/// `self` is hygienic. The `self` in the receiver of a method that the callback
/// receives (`&self`) belongs to the trampoline's expansion; a `self` that the
/// callback writes itself, in its own `quote!`, is another one to rustc. A callback
/// that mixes the received tokens with its own output, for example the received
/// signature with a body it writes, must use the `self` token of the payload in that
/// body. Otherwise rustc reports `E0424` ("cannot find value `self` in this
/// scope"). Take the token from the receiver of the parsed signature:
///
/// ```
/// # use announce_core as announce;
/// use announce::format::Input;
/// use template_quote::quote;
///
/// // For `trait Get { fn get(&self) -> u8; }`: an impl that forwards `get` to a field.
/// fn forward(input: &Input) -> syn::Result<proc_macro2::TokenStream> {
///     let item = match input.entries[0].item_resolved()? {
///         syn::Item::Trait(t) => t,
///         _ => return Err(syn::Error::new(proc_macro2::Span::call_site(), "expected a trait")),
///     };
///     let sig = match &item.items[0] {
///         syn::TraitItem::Fn(f) => &f.sig,
///         _ => return Err(syn::Error::new(proc_macro2::Span::call_site(), "expected a method")),
///     };
///     let (trait_name, name) = (&item.ident, &sig.ident);
///     // The `self` of the payload: a `quote! { self.inner }` here would not match `#sig`.
///     let this = &sig.receiver().expect("a method with a receiver").self_token;
///     Ok(quote! {
///         impl #trait_name for Wrapper { #sig { #this.inner.#name() } }
///     })
/// }
///
/// let input: Input = syn::parse_quote! { [cb!] a::Get! => [] { trait Get { fn get(&self) -> u8; } } };
/// let out = forward(&input).unwrap().to_string();
/// assert!(out.contains("fn get (& self) -> u8 { self . inner . get () }"), "{}", out);
/// ```
#[derive(Clone, Debug)]
pub struct Input {
    /// The version of the prefix `@announce_format "VERSION"` that the call started
    /// with ([`ANNOUNCE_FORMAT`](crate::format::ANNOUNCE_FORMAT) when there is one), or `None` for a call without it
    /// (written by hand). A call with another version does not parse.
    ///
    /// [`forward`](Self::forward), [`fetch`](Self::fetch) and [`gather`](Self::gather)
    /// always write the prefix with the version of this crate, whatever this field is.
    pub format: Option<String>,
    /// The global options group `(..)`. [`forward`](Self::forward) passes it on
    /// unchanged. [`fetch`](Self::fetch) and [`gather`](Self::gather) add
    /// `__announce_fetched(..)` to it, which records what they fetched (to detect
    /// a continuation that is not a trampoline).
    pub options: Option<TokenStream>,
    /// The continuation list; its head is the callback itself.
    pub list: ContList,
    /// Newest first.
    pub entries: Vec<Entry>,
    /// REST: tokens after the entries, untouched by the protocol.
    pub rest: TokenStream,
}

impl Parse for Input {
    fn parse(input: ParseStream) -> Result<Self> {
        let format = parse_format(input)?;
        // The `@__announce_self { path }` and `@__announce_dollar { $ }` prefixes are for
        // trampolines: skip them if a callback receives them.
        while input.peek(Token![@]) {
            let fork = input.fork();
            let _: Token![@] = fork.parse()?;
            match fork.parse::<Ident>() {
                Ok(i) if i == "__announce_dollar" || i == "__announce_self" => {
                    let _g: proc_macro2::Group = fork.parse()?;
                    syn::parse::discouraged::Speculative::advance_to(input, &fork);
                }
                _ => break,
            }
        }
        let options = if input.peek(syn::token::Paren) {
            let o;
            syn::parenthesized!(o in input);
            Some(o.parse()?)
        } else {
            None
        };
        let content;
        syn::bracketed!(content in input);
        let list = content.parse()?;
        let mut entries = Vec::new();
        loop {
            let fork = input.fork();
            match fork.parse::<Entry>() {
                Ok(e) => {
                    entries.push(e);
                    syn::parse::discouraged::Speculative::advance_to(input, &fork);
                }
                Err(e) => {
                    // `KEY =>` means an entry was intended: report it instead of silently
                    // treating it as REST (`KEY => [` or `KEY => {` only; `foo! => bar` is valid
                    // REST).
                    let probe = input.fork();
                    if probe.parse::<Cont>().is_ok()
                        && probe.parse::<Token![=>]>().is_ok()
                        && (probe.peek(syn::token::Bracket) || probe.peek(syn::token::Brace))
                    {
                        return Err(syn::Error::new(
                            e.span(),
                            format!("announce: malformed entry: {}", e),
                        ));
                    }
                    break;
                }
            }
        }
        Ok(Input {
            format,
            options,
            list,
            entries,
            rest: input.parse()?,
        })
    }
}

impl Input {
    /// Entries in the order their definitions were visited (oldest first).
    pub fn entries_in_order(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().rev()
    }

    /// Fetches more definitions, then calls this callback again. It invokes
    /// `new[0]` with the list `[new.., <this list>]`, so the new entries arrive in
    /// front of the old ones.
    ///
    /// The paths are recorded in the options group as `__announce_fetched(..)`. If
    /// this callback is called again with a recorded path but no entry for it, that
    /// path is not an `#[announce]` trampoline. Then `fetch` emits a
    /// `compile_error!` instead of fetching until the recursion limit. A callback
    /// that fetches only what is still missing (as [`gather`](Self::gather) does)
    /// never meets that error for a trampoline.
    pub fn fetch(&self, new: impl IntoIterator<Item = Cont>) -> TokenStream {
        self.fetch_conts(new.into_iter().collect())
    }

    /// What [`fetch`](Self::fetch) and [`gather`](Self::gather) share: refuses a continuation
    /// that was fetched before and left no entry, and records the new ones.
    fn fetch_conts(&self, new: Vec<Cont>) -> TokenStream {
        // Already fetched once, but no entry came back: not a trampoline.
        let fetched = self.fetched_paths();
        if let Some(c) = new
            .iter()
            .find(|c| fetched.contains(&path_key(&c.path())) && self.entry_for(c).is_none())
        {
            let msg = format!(
                "announce: `{}` was fetched but did not provide a definition; is it an `#[announce]` trampoline?",
                c.to_token_stream()
            );
            return quote! { compile_error! { #msg } };
        }
        let mut options: Vec<TokenStream> = self.option_items();
        if !new.is_empty() {
            let paths = new.iter().map(|c| c.path());
            options.push(quote! { __announce_fetched(#(#paths),*) });
        }
        let opts = if options.is_empty() {
            None
        } else {
            Some(quote! { #(#options),* })
        };
        let list: ContList = new.into_iter().chain(self.list.0.iter().cloned()).collect();
        let (entries, rest) = (&self.entries, &self.rest);
        list.invoke_with_options(opts.as_ref(), quote! { #(#entries)* #rest })
    }

    /// Whether the global options group contains the ident `name`.
    pub fn has_option(&self, name: &str) -> bool {
        self.options.as_ref().map_or(false, |o| {
            o.clone()
                .into_iter()
                .any(|tt| matches!(tt, proc_macro2::TokenTree::Ident(i) if i == name))
        })
    }

    /// The comma-separated elements of the options group.
    pub(crate) fn option_items(&self) -> Vec<TokenStream> {
        crate::tokens::split_commas(self.options.clone().unwrap_or_default())
            .into_iter()
            .map(|entry| entry.into_iter().collect())
            .collect()
    }

    fn fetched_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for item in self.option_items() {
            let parsed: Result<Meta> = syn::parse2(item);
            if let Ok(m) = parsed {
                if m.path.is_ident("__announce_fetched") {
                    let paths: Result<Punctuated<Path, Token![,]>> =
                        m.parse_args_with(Punctuated::parse_terminated);
                    if let Ok(paths) = paths {
                        out.extend(paths.iter().map(path_key));
                    }
                }
            }
        }
        out
    }

    /// Parses REST as `T`.
    pub fn rest_as<T: Parse>(&self) -> Result<T> {
        syn::parse2(self.rest.clone())
    }

    /// The entry whose key names `cont` (compared by macro path, with generic
    /// arguments ignored), newest first.
    pub fn entry_for(&self, cont: &Cont) -> Option<&Entry> {
        let want = path_key(&cont.path());
        self.entries
            .iter()
            .find(|e| path_key(&e.key.path()) == want)
    }

    /// Asks for definitions: "give me these, then call me again".
    ///
    /// Returns [`Gather::Ready`] with one entry per requested continuation, in
    /// order, when all are present. Otherwise it returns [`Gather::Fetch`]: tokens
    /// that fetch the missing ones and call this callback again.
    ///
    /// ```
    /// # use announce_core as announce;
    /// # use announce::format::{Cont, Gather, Input};
    /// # use proc_macro2::TokenStream;
    /// # fn run(input: Input, needed: Vec<Cont>) -> syn::Result<TokenStream> {
    /// let entries = match input.gather(needed) {
    ///     Gather::Ready(e) => e,
    ///     Gather::Fetch(ts) => return Ok(ts),
    /// };
    /// # Ok(entries.iter().map(|e| e.item.clone()).collect())
    /// # }
    /// #
    /// # let needed = || vec![Cont::bang(syn::parse_quote!(a::S))];
    /// # let input: Input = syn::parse_quote! { [cb!] a::S! => [] { struct S; } };
    /// # assert_eq!(run(input, needed())?.to_string(), "struct S ;");
    /// # let out = run(syn::parse_quote! { [cb!] }, needed())?.to_string();
    /// # assert!(out.starts_with("a :: S !") && out.contains("cb !"), "{}", out);
    /// # Ok::<(), syn::Error>(())
    /// ```
    pub fn gather(&self, needed: impl IntoIterator<Item = Cont>) -> Gather<'_> {
        let needed: Vec<Cont> = needed.into_iter().collect();
        // A callback asking for itself (or for its own head path) would
        // re-fetch forever.
        if let Some(head) = self.list.0.first() {
            if let Some(c) = needed
                .iter()
                .find(|c| path_key(&c.path()) == path_key(&head.path()))
            {
                let msg = format!(
                    "announce: `gather` asked for `{}`, which is the callback itself; \
                     request the definitions' trampolines instead",
                    c.to_token_stream()
                );
                return Gather::Fetch(quote! { compile_error! { #msg } });
            }
        }
        let mut missing: Vec<Cont> = Vec::new();
        for c in &needed {
            if self.entry_for(c).is_none()
                && !missing
                    .iter()
                    .any(|m| path_key(&m.path()) == path_key(&c.path()))
            {
                missing.push(c.clone());
            }
        }
        if missing.is_empty() {
            return Gather::Ready(
                needed
                    .iter()
                    .map(|c| self.entry_for(c).expect("checked above"))
                    .collect(),
            );
        }
        Gather::Fetch(self.fetch_conts(missing))
    }

    /// Whether this call is the attribute query that `#[announce(my_lib::check, ..)]` sends to its
    /// checks: the last element of the list is the hidden macro `finish!` of announce, a path that
    /// ends with `__private::finish` (`::announce::__private::finish!`; the leading part is the
    /// path of the `announce` crate, as the definer gave it).
    ///
    /// The query is an ordinary `Input` with one entry, `NAME! => [..] { ITEM }`. Only a check
    /// answers it, with [`answer`](Self::answer) (`announce::check` has the protocol).
    /// [`callback()`](crate::format::callback) and
    /// [`transformer()`](crate::transform::transformer) report an error when they get one.
    ///
    /// ```
    /// # use announce_core as announce;
    /// use announce::format::Input;
    /// let query: Input = syn::parse_quote! {
    ///     [a::check!, ::announce::__private::finish!] S! => [] { struct S; } { [1u64; attr ()] }
    /// };
    /// assert!(query.is_attrs_query());
    /// let call: Input = syn::parse_quote! { [cb!] a::S! => [] { struct S; } };
    /// assert!(!call.is_attrs_query());
    /// ```
    pub fn is_attrs_query(&self) -> bool {
        match self.list.0.last() {
            Some(Cont::Bang(p)) => {
                let mut names = p.segments.iter().rev().map(|s| &s.ident);
                matches!(
                    (names.next(), names.next()),
                    (Some(a), Some(b)) if a == "finish" && b == "__private"
                )
            }
            _ => false,
        }
    }

    /// An error for a callback or a transformer (`who`) that got the attribute query.
    pub(crate) fn refuse_query(&self, who: &str) -> Result<()> {
        if !self.is_attrs_query() {
            return Ok(());
        }
        Err(syn::Error::new(
            Span::call_site(),
            format!(
                "announce: this {who} received the attribute query that `#[announce]` sends to \
                 its checks (the last element of its list is the `finish!` of announce), and only \
                 a check answers it. Is the {who} listed in `#[announce(..)]`? That list is for \
                 checks: name a {who} in the call of a trampoline instead. See the \
                 `announce::check` docs",
                who = who
            ),
        ))
    }

    /// Answers the attribute query for a check that owns the names `owned`: the call to the
    /// next element of the list. It is a transformer step. The call has the prefix
    /// `@announce_format "2"`, the list without its head, the entry with `attrs(..)` added to
    /// its `META` (nothing is added if `owned` is empty), and the rest unchanged. The `META` of
    /// the call ends with a comma, so that a `macro_rules!` check can write its own element after
    /// it.
    ///
    /// A repeated name is kept once, and a raw identifier (`r#type`) is its plain name. The
    /// result is a `compile_error!` in these cases:
    ///
    /// - a name is reserved (a name that rustc, a standard tool or announce uses);
    /// - the list is empty, does not start with a macro, or has no element after its head;
    /// - the call is not the attribute query ([`is_attrs_query`](Self::is_attrs_query));
    /// - the query has not exactly one entry.
    ///
    /// [`checker`](crate::check::checker) does this for a proc-macro check, and also runs the
    /// check. The [module docs](crate::check#the-query) have the protocol.
    ///
    /// ```
    /// # use announce_core as announce;
    /// use announce::format::Input;
    /// let query: Input = syn::parse_quote! {
    ///     @announce_format "2"
    ///     [a::check!, b::check!, ::announce::__private::finish!]
    ///     S! => [] { struct S; }
    ///     { [1u64; attr ()] }
    /// };
    /// // `a::check` owns `my_lib`: the call goes to `b::check`.
    /// let out = query.answer(&[syn::parse_quote!(my_lib)]).to_string();
    /// assert!(out.starts_with("b :: check !"), "{}", out);
    /// assert!(out.contains("S ! => [attrs (my_lib) ,] { struct S ; }"), "{}", out);
    /// ```
    pub fn answer(&self, owned: &[Ident]) -> TokenStream {
        self.try_answer(owned)
            .unwrap_or_else(|e| e.to_compile_error())
    }

    /// [`answer`](Self::answer) with the error returned as a [`syn::Error`].
    pub(crate) fn try_answer(&self, owned: &[Ident]) -> Result<TokenStream> {
        let here = Span::call_site();
        let owned = OwnedAttrs::from_idents(owned.iter().cloned());
        owned.check_names()?;
        let mut it = self.list.0.iter();
        if !matches!(it.next(), Some(Cont::Bang(_))) {
            return Err(syn::Error::new(here, "announce: the list of the attribute query is empty or does not start with a macro: it must start with the macro that is called (this check) and end with `finish!`. A check before this one did not forward its list (without its own first element)"));
        }
        if !matches!(it.clone().next(), Some(Cont::Bang(_))) {
            return Err(syn::Error::new(here, "announce: the attribute query has no macro to call after this check: the list ends with this check, and `finish!` must end it. A check before this one forwarded too little of its list"));
        }
        if !self.is_attrs_query() {
            return Err(syn::Error::new(here, "announce: this check received a call that is not the attribute query that `#[announce]` sends (the last element of the list of the query is the `finish!` of announce). If it is the query, a check before this one dropped the end of its list. See the `announce::check` docs"));
        }
        let entry = match self.entries.as_slice() {
            [entry] => entry,
            entries => {
                return Err(syn::Error::new(
                    here,
                    format!(
                        "announce: the attribute query must have exactly one entry, `NAME! => [..] {{ ITEM }}`, but this one has {}. A check before this one changed the query: a check must forward the entry, and may only add `attrs(name, ..)` to its `META`",
                        entries.len()
                    ),
                ));
            }
        };
        let mut meta: Vec<Meta> = entry.meta.clone();
        if !owned.is_empty() {
            meta.push(syn::parse2(owned.to_token_stream())?);
        }
        let tail: ContList = it.cloned().collect();
        let (key, item, rest) = (&entry.key, &entry.item, &self.rest);
        Ok(tail.invoke_with_options(
            self.options.as_ref(),
            quote! { #key => [ #(#meta ,)* ] { #item } #rest },
        ))
    }

    /// Continues the chain: drops the head and invokes the next element. Returns
    /// `None` if the head was the last element.
    pub fn forward(&self) -> Option<TokenStream> {
        if self.list.0.len() < 2 {
            return None;
        }
        let tail: ContList = self.list.0[1..].iter().cloned().collect();
        let (entries, rest) = (&self.entries, &self.rest);
        Some(tail.invoke_with_options(self.options.as_ref(), quote! { #(#entries)* #rest }))
    }
}

/// Result of [`Input::gather`].
pub enum Gather<'a> {
    /// All requested definitions are present, in the requested order.
    Ready(Vec<&'a Entry>),
    /// Emit these tokens: they fetch the missing definitions and call back.
    Fetch(TokenStream),
}

fn path_key(p: &Path) -> String {
    let mut p = p.clone();
    for seg in &mut p.segments {
        seg.arguments = syn::PathArguments::None;
    }
    p.to_token_stream().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::TypeLeak;
    use crate::test_util::s;
    use proc_macro2::{Punct, Spacing};

    #[test]
    fn input_roundtrip_and_meta() {
        let input: Input = syn::parse_quote! {
            [cb!, #[derive(p::D)] N]
            a::F! => [x::check(1), mock(::core::iter::Iterator)] { pub trait F {} }
            #[derive(p::D)] M => [] { pub struct S; }
            (rest)
        };
        assert_eq!(input.list.0.len(), 2);
        assert_eq!(input.entries.len(), 2);
        assert_eq!(s(&input.entries[0].meta[0]), "x::check(1)");
        assert_eq!(
            s(input.entries[0].find_meta("check").unwrap().args.clone()),
            "1"
        );
        assert!(input.entries[0].find_meta("check").is_some());
        assert_eq!(
            s(input.entries[0].mock().unwrap()),
            "::core::iter::Iterator"
        );
        assert_eq!(s(input.entries[1].key.path()), "p::D");
        assert_eq!(s(&input.rest), "(rest)");
        let order: Vec<String> = input.entries_in_order().map(|e| s(e.key.path())).collect();
        assert_eq!(order, ["p::D", "a::F"]);
        let fwd = input.forward().unwrap().to_string();
        assert!(fwd.contains("__AnnouncePayload"), "{}", fwd);
    }

    /// The query for `S`, as `a::check!` gets it.
    fn query() -> Input {
        syn::parse_quote! {
            @announce_format "2"
            [a::check!, b::check!, ::announce::__private::finish!]
            S! => [] { struct S; }
            { [1u64; attr (x)] }
        }
    }

    /// Plays the call that `answer` made, as the next check receives it.
    fn received(call: TokenStream) -> Input {
        syn::parse2(syn::parse2::<syn::Macro>(call).unwrap().tokens).unwrap()
    }

    #[test]
    fn the_attribute_query_is_an_input_with_one_entry() {
        let q = query();
        assert!(q.is_attrs_query());
        assert_eq!(q.format.as_deref(), Some("2"));
        assert_eq!(q.entries.len(), 1);
        assert_eq!(s(q.entries[0].key.path()), "S");
        assert!(q.entries[0].meta.is_empty());
        assert_eq!(s(&q.entries[0].item), "structS;");
        assert_eq!(s(&q.rest), "{[1u64;attr(x)]}");
        // Only a list that ends with the `finish!` of announce is a query, whatever the path of the
        // `announce` crate is.
        for last in [
            "::announce::__private::finish!",
            "ann::__private::finish!",
            "crate::__private::finish!",
            "::my_lib::announce::__private::finish!",
        ] {
            let i: Input =
                syn::parse_str(&format!("[a!, {}] S! => [] {{ struct S; }}", last)).unwrap();
            assert!(i.is_attrs_query(), "{}", last);
        }
        for list in [
            "[]",
            "[a!]",
            "[a!, finish!]",
            "[a!, __private::other!]",
            "[a!, x::finish!]",
            "[a!, ::announce::__private::finish!, cb!]",
            "[#[derive(p::D)] N]",
        ] {
            let i: Input = syn::parse_str(&format!("{} S! => [] {{ struct S; }}", list)).unwrap();
            assert!(!i.is_attrs_query(), "{}", list);
        }
    }

    #[test]
    fn answer_adds_attrs_to_the_meta_and_calls_the_next_element() {
        let out = s(query().answer(&crate::test_util::idents(&["a", "c"])));
        assert_eq!(
            out,
            "b::check!{@announce_format\"2\"[b::check!,::announce::__private::finish!]S!=>[attrs(a,c),]{structS;}{[1u64;attr(x)]}}"
        );
        // Nothing is added for a check that owns no name.
        let out = s(query().answer(&[]));
        assert_eq!(
            out,
            "b::check!{@announce_format\"2\"[b::check!,::announce::__private::finish!]S!=>[]{structS;}{[1u64;attr(x)]}}"
        );
        // A repeated name is kept once, and a raw identifier is its plain name.
        let names = [
            syn::parse_quote!(a),
            syn::parse_quote!(r#a),
            syn::parse_quote!(r#b),
        ];
        assert!(s(query().answer(&names)).contains("[attrs(a,b),]"));
    }

    #[test]
    fn two_checks_answer_with_two_elements_in_the_meta() {
        let first = received(query().answer(&crate::test_util::idents(&["a"])));
        assert!(first.is_attrs_query());
        assert_eq!(first.list.0.len(), 2);
        assert_eq!(s(&first.entries[0].meta[0]), "attrs(a)");
        let second = first.answer(&crate::test_util::idents(&["b", "a"]));
        assert_eq!(
            s(&second),
            "::announce::__private::finish!{@announce_format\"2\"[::announce::__private::finish!]S!=>[attrs(a),attrs(b,a),]{structS;}{[1u64;attr(x)]}}"
        );
        let last = received(second);
        assert_eq!(s(&last.list), "[::announce::__private::finish!]");
        // The names are merged, in the order of first use.
        let names: Vec<String> = last.entries[0]
            .owned_attrs()
            .iter()
            .map(|n| n.to_string())
            .collect();
        assert_eq!(names, ["a", "b"]);
        // A check that owns nothing in between changes nothing.
        let mid = received(query().answer(&crate::test_util::idents(&["a"])));
        let after = received(mid.answer(&[]));
        assert_eq!(s(&after.entries[0].meta[0]), "attrs(a)");
    }

    #[test]
    fn answer_is_a_compile_error_for_a_call_that_does_not_fit() {
        use crate::test_util::idents;
        let err = |input: Input, owned: &[&str]| {
            let out = s(input.answer(&idents(owned)));
            assert!(out.starts_with("::core::compile_error!"), "{}", out);
            out
        };
        // Not the query: a callback call, and a list that lost its end.
        let call: Input = syn::parse_quote! { [a!, b!] S! => [] { struct S; } };
        assert!(err(call, &[]).contains("isnottheattributequery"));
        // Not exactly one entry.
        let none: Input = syn::parse_quote! { [a!, ::p::__private::finish!] };
        assert!(err(none, &[]).contains("exactlyoneentry"));
        let two: Input = syn::parse_quote! {
            [a!, ::p::__private::finish!] S! => [] { struct S; } T! => [] { struct T; }
        };
        assert!(err(two, &[]).contains("exactlyoneentry"));
        // The list: empty, no macro first, nothing after the head.
        for (list, said) in [
            ("[]", "muststartwiththemacrothatiscalled"),
            ("[#[derive(A)], b!]", "muststartwiththemacrothatiscalled"),
            ("[a!]", "nomacrotocallafterthischeck"),
            ("[a!, #[derive(A)]]", "nomacrotocallafterthischeck"),
        ] {
            let i: Input = syn::parse_str(&format!("{} S! => [] {{ struct S; }}", list)).unwrap();
            assert!(err(i, &[]).contains(said), "{}", list);
        }
        // A reserved name.
        assert!(err(query(), &["doc"]).contains("`doc`cannotbeanownedattributename"));
    }

    #[test]
    fn a_callback_and_a_transformer_refuse_the_attribute_query() {
        let q = template_quote::quote! {
            [a!, ::announce::__private::finish!] S! => [] { struct S; } { st }
        };
        let out = s(crate::format::callback(q.clone(), |_| unreachable!()));
        assert!(
            out.starts_with("::core::compile_error!")
                && out.contains("thiscallbackreceivedtheattributequery")
                && out.contains("onlyacheckanswersit"),
            "{}",
            out
        );
        let out = s(crate::transform::transformer(q, |_| unreachable!()));
        assert!(
            out.starts_with("::core::compile_error!")
                && out.contains("thistransformerreceivedtheattributequery"),
            "{}",
            out
        );
        // The same input without the `finish!` is an ordinary call.
        let call = template_quote::quote! { [a!, cb!] S! => [] { struct S; } };
        assert!(!s(crate::transform::transformer(call, Ok)).contains("compile_error"));
    }

    #[test]
    fn fetch_prepends_and_returns() {
        let input: Input = syn::parse_quote! { [me!, next!] a::F! => [] { struct S; } (rest) };
        let out = s(input.fetch([Cont::bang(syn::parse_quote!(g::G))]));
        assert_eq!(
            out,
            "g::G!{@announce_format\"2\"(__announce_fetched(g::G))[g::G!,me!,next!]a::F!=>[]{structS;}(rest)}"
        );
        assert_eq!(Cont::bang(syn::parse_quote!(a::F)), input.entries[0].key);
        let out = s(input.fetch([]));
        assert_eq!(
            out,
            "me!{@announce_format\"2\"[me!,next!]a::F!=>[]{structS;}(rest)}"
        );
    }

    #[test]
    fn fetch_of_a_path_that_left_no_entry_is_an_error() {
        // `g::G` was fetched, and the callback is called again with no entry for it.
        let again: Input = syn::parse_quote! {
            (__announce_fetched(g::G)) [me!] a::F! => [] { struct S; }
        };
        let out = s(again.fetch([Cont::bang(syn::parse_quote!(g::G))]));
        assert_eq!(
            out,
            "compile_error!{\"announce:`g::G!`wasfetchedbutdidnotprovideadefinition;isitan`#[announce]`trampoline?\"}"
        );
        let from_gather = match again.gather([Cont::bang(syn::parse_quote!(g::G))]) {
            Gather::Fetch(ts) => s(ts),
            Gather::Ready(_) => panic!(),
        };
        assert_eq!(out, from_gather);
        let out = s(again.fetch([Cont::bang(syn::parse_quote!(g::G<u8>))]));
        assert!(out.contains("wasfetchedbutdidnotprovide"), "{}", out);
        // A path that did answer may be fetched again; other paths are fetched as usual.
        let answered: Input = syn::parse_quote! {
            (mine, __announce_fetched(g::G)) [me!] g::G! => [] { struct G; }
        };
        let out = s(answered.fetch([Cont::bang(syn::parse_quote!(g::G))]));
        assert!(
            out.starts_with("g::G!{@announce_format\"2\"(mine,__announce_fetched(g::G),__announce_fetched(g::G))"),
            "{}",
            out
        );
        let out = s(answered.fetch([Cont::bang(syn::parse_quote!(h::H))]));
        assert!(
            out.starts_with("h::H!{@announce_format\"2\"(mine,__announce_fetched(g::G),__announce_fetched(h::H))"),
            "{}",
            out
        );
        let out = s(again.fetch([
            Cont::bang(syn::parse_quote!(h::H)),
            Cont::bang(syn::parse_quote!(g::G)),
        ]));
        assert!(out.starts_with("compile_error!"), "{}", out);
    }

    #[test]
    fn fetch_and_gather_share_the_record() {
        let input: Input = syn::parse_quote! { [me!] };
        let first = match input.gather([Cont::bang(syn::parse_quote!(g::G))]) {
            Gather::Fetch(ts) => ts,
            Gather::Ready(_) => panic!(),
        };
        assert_eq!(
            s(&first),
            "g::G!{@announce_format\"2\"(__announce_fetched(g::G))[g::G!,me!]}"
        );
        let body: Input =
            syn::parse2(template_quote::quote! { (__announce_fetched(g::G)) [me!] }).unwrap();
        assert!(s(body.fetch([Cont::bang(syn::parse_quote!(g::G))]))
            .contains("wasfetchedbutdidnotprovide"));
        let raw = input.fetch([Cont::bang(syn::parse_quote!(g::G))]);
        assert_eq!(
            s(&raw),
            "g::G!{@announce_format\"2\"(__announce_fetched(g::G))[g::G!,me!]}"
        );
        match body.gather([Cont::bang(syn::parse_quote!(g::G))]) {
            Gather::Fetch(ts) => assert!(s(ts).contains("wasfetchedbutdidnotprovide")),
            Gather::Ready(_) => panic!(),
        }
    }

    #[test]
    fn malformed_entry_is_an_error() {
        let r = syn::parse2::<Input>(template_quote::quote! { [cb!] a::F! => { struct S; } });
        assert!(r.err().unwrap().to_string().contains("malformed entry"));
    }

    #[test]
    fn options_are_parsed_and_forwarded() {
        let mut leaker = type_leak::Leaker::new();
        let context = leaker.intern_struct(&syn::parse_quote!(
            struct F<T> {
                a: Local,
                b: Vec<T>,
            }
        ));
        let tl = TypeLeak::new(
            syn::parse_quote!(::my::__repeater),
            7,
            context,
            leaker.into_referrer(),
        );
        let meta = tl.meta();
        let input: Input = syn::parse_quote! {
            (type_leak) [me!, next!]
            a::F! => [#meta] { struct F<T>(T); }
            (rest)
        };
        assert!(input.has_option("type_leak"));
        let fwd = input.forward().unwrap().to_string().replace(' ', "");
        assert!(
            fwd.starts_with("next!{@announce_format\"2\"(type_leak)[next!]a::F!=>"),
            "{}",
            fwd
        );
        let fetch = input
            .fetch([Cont::bang(syn::parse_quote!(g::G))])
            .to_string()
            .replace(' ', "");
        assert!(
            fetch.starts_with(
                "g::G!{@announce_format\"2\"(type_leak,__announce_fetched(g::G))[g::G!,me!,next!]"
            ),
            "{}",
            fetch
        );
        let read = input.entries[0].type_leak().unwrap().unwrap();
        assert_eq!(read.id, 7);
        assert_eq!(read.referrer, tl.referrer);
        let plain: Input = syn::parse_quote! { [me!] a::F! => [] { struct F; } };
        assert!(!plain.has_option("type_leak"));
        assert!(plain.entries[0].type_leak().unwrap().is_none());
    }

    #[test]
    fn rest_like_an_entry_without_meta_is_rest() {
        let i: Input = syn::parse_quote! { [cb!] foo! => bar };
        assert!(i.entries.is_empty());
        assert_eq!(i.rest.to_string().replace(' ', ""), "foo!=>bar");
    }

    #[test]
    fn gather_refuses_self_request() {
        let i: Input = syn::parse_quote! { [me!] };
        match i.gather([Cont::bang(syn::parse_quote!(me))]) {
            Gather::Fetch(ts) => assert!(ts.to_string().contains("which is the callback itself")),
            Gather::Ready(_) => panic!(),
        }
    }

    #[test]
    fn option_items_split_the_options_group_at_the_commas() {
        let input: Input = syn::parse_quote! {
            (expr, other, ns(1, 2)) [cb!] a::F! => [] { struct F; } REST
        };
        let items: Vec<String> = input.option_items().into_iter().map(s).collect();
        assert_eq!(items, ["expr", "other", "ns(1,2)"]);
        assert!(input.has_option("other"));
        let plain: Input = syn::parse_quote! { [cb!] REST };
        assert!(plain.option_items().is_empty());
    }

    fn mk_dollar() -> Punct {
        Punct::new('$', Spacing::Alone)
    }

    #[test]
    fn input_skips_a_leading_dollar_prefix() {
        let dollar = mk_dollar();
        let ts = template_quote::quote! {
            @ __announce_dollar { #dollar }
            (opt) [cb!, n!]
            a::F! => [x::check(1)] { struct S; }
            (rest)
        };
        let input: Input = syn::parse2(ts).unwrap();
        assert_eq!(s(input.options.as_ref().unwrap()), "opt");
        assert!(input.has_option("opt"));
        assert_eq!(input.list.0.len(), 2);
        assert_eq!(s(&input.list), "[cb!,n!]");
        assert_eq!(input.entries.len(), 1);
        assert_eq!(s(input.entries[0].key.path()), "a::F");
        assert_eq!(s(&input.entries[0].meta[0]), "x::check(1)");
        assert_eq!(s(&input.rest), "(rest)");
        let out = s(input.forward().unwrap());
        assert!(!out.contains("__announce_dollar"), "{}", out);
    }

    #[test]
    fn input_dollar_prefix_without_options() {
        let dollar = mk_dollar();
        let ts = template_quote::quote! { @ __announce_dollar { #dollar } [cb!] };
        let input: Input = syn::parse2(ts).unwrap();
        assert!(input.options.is_none());
        assert_eq!(input.list.0.len(), 1);
        assert!(input.entries.is_empty());
        assert!(input.rest.is_empty());
    }

    #[test]
    fn input_skips_the_self_and_dollar_prefixes() {
        let dollar = mk_dollar();
        let ts = template_quote::quote! {
            @ __announce_self { ::a::F }
            @ __announce_dollar { #dollar }
            [cb!, n!] REST
        };
        let input: Input = syn::parse2(ts).unwrap();
        assert!(input.options.is_none());
        assert_eq!(s(&input.list), "[cb!,n!]");
        assert_eq!(s(&input.rest), "REST");
        // Either one alone, and the self prefix before the options group.
        let ts = template_quote::quote! { @ __announce_self { F } (o) [cb!] };
        let input: Input = syn::parse2(ts).unwrap();
        assert!(input.has_option("o"));
        assert_eq!(input.list.0.len(), 1);
        let ts = template_quote::quote! { @ __announce_self { F } [cb!, n!] };
        let out = s(syn::parse2::<Input>(ts).unwrap().forward().unwrap());
        assert!(!out.contains("__announce_self"), "{}", out);
    }

    #[test]
    fn input_rejects_other_prefixes() {
        assert!(syn::parse2::<Input>(template_quote::quote! { @ other { x } [cb!] }).is_err());
        assert!(syn::parse2::<Input>(template_quote::quote! { @ [cb!] }).is_err());
        let dollar = mk_dollar();
        let ts = template_quote::quote! { @ __announce_dollar { #dollar } };
        assert!(syn::parse2::<Input>(ts).is_err());
    }
}
