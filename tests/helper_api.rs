//! Every public item of the former `announce-helper` crate is reachable as
//! `announce::helper::*`, from a crate that does not depend on `announce-core`, which
//! holds the code.
//!
//! The functions `callback` and `transformer` take and return `proc_macro2` streams, so
//! they are called here directly. The macros `callback!` and `transformer!` of the same
//! names (kept for compatibility) define `#[proc_macro]` functions, so they can only be
//! expanded in a proc-macro crate. The subcrate `derive` (src/lib.rs) does that, also
//! with `announce` as its only link to the code. Here their paths are resolved.

use announce::helper::{
    // Functions.
    callback,
    check,
    check_trait,
    check_type,
    format_prefix,
    gensym,
    is_expression_position,
    payload,
    redirect,
    remove_attributes,
    same_context,
    signature_only,
    transformer,
    try_same_context,
    // Types.
    CheckCall,
    CheckInput,
    Cont,
    ContList,
    Entry,
    Gather,
    Input,
    Meta,
    OwnedAttrs,
    Query,
    TypeLeak,
    // Constants.
    ANNOUNCE_FORMAT,
};
// Modules.
use announce::helper::{attrs, type_leak};
// The names `callback` and `transformer` above are also the macros (defined with
// `#[macro_export]` in `announce-core`, re-exported by `helper`): a function and a macro
// of one name are in different namespaces, so one `use` imports both. The macros are not
// expanded here (they emit `#[proc_macro]`); `callback!` and `transformer!` are tested in
// the test files through the subcrate `derive`.

use proc_macro2::TokenStream;
use syn::parse::ParseStream;
use syn::visit_mut::VisitMut;
use template_quote::ToTokens;

fn squash(ts: impl ToTokens) -> String {
    ts.to_token_stream()
        .to_string()
        .split_whitespace()
        .collect()
}

#[test]
fn input_entries_and_conts() {
    let input: Input = syn::parse_quote! {
        (expr, other)
        [cb!, tail!]
        a::F! => [my_lib::check, mock(::core::iter::Iterator), attrs(my_lib), info(k = v)] {
            pub trait F {}
        }
        REST tokens
    };
    assert!(is_expression_position(input.options.as_ref().unwrap()));
    assert!(input.has_option("other"));
    assert_eq!(input.option_items().len(), 2);
    assert_eq!(squash(&input.rest), "RESTtokens");
    assert_eq!(
        input.rest_as::<TokenStream>().unwrap().to_string(),
        "REST tokens"
    );

    let entry: &Entry = &input.entries[0];
    assert!(entry.has_check("check"));
    assert!(entry.mock().is_some());
    assert!(entry.owned_attrs().contains("my_lib"));
    assert!(entry.type_leak().unwrap().is_none());
    let meta: &Meta = entry.find_meta("info").unwrap();
    assert_eq!(meta.name_values().unwrap().len(), 1);
    let args: TokenStream = meta
        .parse_args_with(|input: ParseStream| input.parse())
        .unwrap();
    assert_eq!(squash(args), "k=v");
    assert!(matches!(entry.item().unwrap(), syn::Item::Trait(_)));
    assert!(entry.item_without_owned_attrs().is_ok());
    assert_eq!(input.entries_in_order().count(), 1);

    // Continuations.
    let a = Cont::bang(syn::parse_quote!(a::F<u8>));
    assert_eq!(squash(a.to_token_stream()), "a::F!");
    let d = Cont::derive(syn::parse_quote!(a::D));
    assert_eq!(squash(d.path()), "a::D");
    let mut list: ContList = [a.clone(), d].into_iter().collect();
    list.name_dummies();
    assert_eq!(list.0.len(), 2);
    assert!(input.entry_for(&a).is_some());
    let out = ContList(vec![a.clone()]).invoke(TokenStream::new());
    assert!(squash(out).starts_with("a::F!{@announce_format\"1\"[a::F!]"));
    let out = ContList(vec![a.clone()])
        .invoke_with_options(Some(&syn::parse_quote!(expr)), TokenStream::new());
    assert!(squash(out).contains("(expr)"));

    // gather / fetch / forward.
    match input.gather(vec![a.clone()]) {
        Gather::Fetch(ts) => assert!(!ts.is_empty()),
        Gather::Ready(entries) => assert_eq!(entries.len(), 1),
    }
    let missing = Cont::bang(syn::parse_quote!(g::G));
    match input.gather(vec![missing.clone()]) {
        Gather::Fetch(ts) => assert!(squash(ts).contains("g::G!")),
        Gather::Ready(_) => panic!("g::G was never fetched"),
    }
    assert!(!input.fetch(vec![missing]).is_empty());
    assert!(input.forward().is_some());
    assert!(input.newest().is_some());
    assert!(input.forward_transformed(input.entries[0].clone()).is_ok());

    let id = gensym("__x_");
    assert!(id.to_string().starts_with("__x_"));
}

#[test]
fn callback_and_transformer_run_closures() {
    // `callback` parses an `Input`, runs the closure and turns errors into `compile_error!`.
    let run = |input: TokenStream| {
        callback(input, |input: Input| {
            let name: syn::Ident = input.rest_as()?;
            let n = input.entries.len();
            Ok(template_quote::quote!(const #name: usize = #n;))
        })
    };
    let out = run(syn::parse_quote! { [cb!] a::S! => [] { struct S; } N });
    assert_eq!(squash(out), "constN:usize=1usize;");
    assert!(squash(run(syn::parse_quote! { [cb!] 1 })).starts_with("::core::compile_error!"));
    assert!(squash(run(syn::parse_quote! { not a callback })).contains("compile_error"));

    // `transformer` hands over the newest entry and forwards the result.
    let run = |input: TokenStream| {
        transformer(input, |mut entry: Entry| {
            entry.meta.push(syn::parse_quote!(seen));
            Ok(entry)
        })
    };
    let out = squash(run(
        syn::parse_quote! { [t!, cb!] b::T! => [] { struct T; } a::S! => [] { struct S; } REST },
    ));
    assert!(out.starts_with("cb!"), "{}", out);
    assert!(out.contains("[seen]{structT;}"), "{}", out);
    assert!(out.contains("structS;"), "{}", out);
    assert!(squash(run(syn::parse_quote! { [t!, cb!] REST })).contains("compile_error"));
    assert!(squash(run(
        syn::parse_quote! { [t!] a::S! => [] { struct S; } REST }
    ))
    .contains("compile_error"));
    // An error of the closure is reported, not forwarded.
    let err = transformer(
        syn::parse_quote! { [t!, cb!] a::S! => [] { struct S; } REST },
        |_| Err(syn::Error::new(proc_macro2::Span::call_site(), "refused")),
    );
    assert!(squash(err).contains("refused"));
}

#[test]
fn derive_route() {
    let list = ContList(vec![Cont::derive(syn::parse_quote!(p::D))]);
    let invoked = list.invoke(TokenStream::new());
    assert!(payload(invoked.clone()).is_some());
    assert!(redirect(invoked, &syn::parse_quote!(::x::Y)).is_some());
    assert!(redirect(TokenStream::new(), &syn::parse_quote!(::x::Y)).is_none());
}

#[test]
fn checks_and_attributes() {
    // `check` answers the query and runs the closure for its own input.
    let q = check(
        syn::parse_quote! { @__announce_attrs [ me!, next! ] { st } },
        &["my_lib"],
        |_| unreachable!("a query is answered without running the check"),
    );
    assert!(squash(q).contains("attrs(my_lib)"));
    let run = check(
        syn::parse_quote! { (a), struct S; },
        &[],
        |c: &mut CheckInput| {
            assert_eq!(squash(&c.args), "a");
            assert!(c.owned_attributes().is_empty());
            Ok(TokenStream::new())
        },
    );
    assert!(run.is_empty());

    // By hand: `CheckCall` and `Query`.
    let call: CheckCall = syn::parse_quote! { @__announce_attrs [ me!, next! ] { st } };
    let query: &Query = match &call {
        CheckCall::Query(q) => q,
        CheckCall::Run(_) => panic!("a query"),
    };
    assert_eq!(query.list.0.len(), 2);
    let owned = OwnedAttrs::from_strs(&["my_lib"]);
    assert!(
        squash(query.answer(&owned)).starts_with("next!{@announce_format\"1\"@__announce_attrs")
    );
    let call: CheckCall = syn::parse_quote! { (a), struct S; };
    let input: CheckInput = match call {
        CheckCall::Run(i) => i,
        CheckCall::Query(_) => panic!("the check's own input"),
    };
    let input = input.with_owned(OwnedAttrs::from_strs(&["x"]));
    assert!(input.owned.contains("x"));

    // The names, found and stripped, through both paths of the module.
    let mut owned = OwnedAttrs::new();
    assert!(owned.is_empty());
    owned.extend(vec![syn::parse_quote!(my_lib)]);
    assert_eq!(owned.names().len(), 1);
    owned.check_names().unwrap();
    assert!(attrs::OwnedAttrs::parse_names(syn::parse_quote!(a, b)).is_ok());
    let mut item: syn::Item = syn::parse_quote! { struct S { #[my_lib(skip)] a: u8 } };
    assert_eq!(owned.find(&item).len(), 1);
    assert!(owned.owns(&owned.find(&item)[0]));
    assert!(owned.strip(&mut item).unwrap());
    let mut item: syn::Item = syn::parse_quote! { #[a] struct S { #[b] x: u8 } };
    assert!(attrs::remove_attributes(&mut item, |a| a.path().is_ident("b")).unwrap());
    assert!(remove_attributes(&mut item, |a| a.path().is_ident("a")).unwrap());

    // The marker checks.
    let krate: syn::Path = syn::parse_quote!(::announce);
    assert!(squash(check_type(&krate, &syn::parse_quote!(S))).contains("::announce::Announce"));
    assert!(squash(check_trait(&krate, &syn::parse_quote!(Tr))).contains("dynTr"));

    // `Query`, `CheckCall` and `OwnedAttrs` are the same types in `attrs` and `helper`.
    let _: Option<attrs::Query> = None::<Query>;
    let _: Option<attrs::CheckCall> = None::<CheckCall>;
}

#[test]
fn type_leak_and_transformers() {
    // `helper::type_leak` is the crate that `announce::type_leak` is.
    let _: announce::type_leak::Leaker = type_leak::Leaker::new();

    let item: syn::ItemStruct = syn::parse_quote! { pub struct S { a: Local, b: u8 } };
    let mut leaker = type_leak::Leaker::with_rule(type_leak::Rules::new().primitive());
    let context = leaker.intern_struct(&item);
    let result = leaker.result();

    // `TypeLeak`: build, write as META, read back, and use type-leak's API on its fields.
    let projection = TypeLeak::projection_of(syn::parse_quote!(::my::R), 7);
    let tl = TypeLeak::new(projection, context, result);
    let referrer = tl.result.clone().finish().unwrap();
    assert_eq!(referrer.iter().count(), 1);
    assert_eq!(squash(referrer.iter().next().unwrap().1), "Local");
    assert!(tl.result.errors().is_empty());
    let back: TypeLeak = syn::parse2(tl.meta()).unwrap();
    assert_eq!(back.projection.id, 7);
    // The visitor of the `Referrer` writes the entries, `complete_args` the use site's arguments.
    let projection = &back.projection;
    let referrer = back.result.clone().finish().unwrap();
    let mut applied = syn::Item::Struct(item.clone());
    referrer
        .visitor(back.context, projection)
        .visit_item_mut(&mut applied);
    assert!(squash(&applied).contains("::my::R"), "{}", squash(&applied));
    let mut at = applied.clone();
    let mut substitute = referrer
        .complete_args(back.context, &[], projection)
        .unwrap();
    substitute.visit_item_mut(&mut at);
    assert_eq!(squash(&at), squash(&applied));
    // `Entry::item_resolved` is the one-line path, and writes the same.
    let meta = tl.meta();
    let input: Input = syn::parse_quote! { [cb!] a::S! => [#meta] { #item } };
    let resolved = input.entries[0].item_resolved().unwrap();
    assert_eq!(squash(&resolved), squash(&applied));

    // `signature_only`, the function behind `announce::signature_only!`.
    let mut f: syn::Item = syn::parse_quote! { fn f() -> u8 { 1 } };
    signature_only(&mut f);
    assert!(!squash(&f).contains('1'));
}

#[test]
fn same_context_checks_the_errors_of_a_table_and_accepts_them() {
    // A table with an error of type-leak: the relative trait path `Base`.
    let item: syn::ItemStruct = syn::parse_quote! { pub struct S<T: Base>(pub T); };
    let mut leaker = type_leak::Leaker::new();
    let context = leaker.intern_struct(&item);
    let result = leaker.result();
    assert_eq!(result.errors().len(), 1);
    let projection = TypeLeak::projection_of(syn::parse_quote!(::my::R), 7);
    let meta = TypeLeak::new(projection, context, result).meta();
    let input = |next: &str| -> TokenStream {
        let next: TokenStream = next.parse().unwrap();
        syn::parse_quote! { ::announce, [sc!, #next] a::S! => [#meta] { #item } }
    };

    // The check, then the next element, which gets the table with the error accepted.
    let out = same_context(input("cb!"));
    let text = squash(&out);
    assert!(text.starts_with("const_:()={"), "{}", text);
    assert!(
        text.contains("InModuleOf_S") && text.contains("cb!{"),
        "{}",
        text
    );
    let call = out.into_iter().last().unwrap();
    let forwarded: Input = match call {
        proc_macro2::TokenTree::Group(call) => syn::parse2(call.stream()).unwrap(),
        other => panic!("the call of the next element, not {}", other),
    };
    let table = forwarded.entries[0].type_leak().unwrap().unwrap();
    assert!(table.result.errors().is_empty());
    assert_eq!(
        squash(forwarded.entries[0].item_resolved().unwrap()),
        squash(&item)
    );

    // `try_same_context` returns the error instead of a `compile_error!`.
    assert!(try_same_context(input("cb!")).is_ok());
    let err = try_same_context(syn::parse_quote! { ::announce [sc!] }).unwrap_err();
    assert!(err.to_string().contains("expected `,`"), "{}", err);
    assert!(squash(same_context(syn::parse_quote! { ::announce [sc!] })).contains("compile_error"));
}

#[test]
fn announce_format_prefix() {
    // The version, the prefix, and `Input::format`.
    assert_eq!(ANNOUNCE_FORMAT, "1");
    assert_eq!(squash(format_prefix()), "@announce_format\"1\"");
    let by_hand: Input = syn::parse_quote! { [cb!] a::F! => [] { struct F; } };
    assert_eq!(by_hand.format, None);
    let prefixed: Input =
        syn::parse_quote! { @announce_format "1" [cb!] a::F! => [] { struct F; } };
    assert_eq!(prefixed.format.as_deref(), Some(ANNOUNCE_FORMAT));
    // Everything that the helpers emit starts with the prefix.
    let out = prefixed.fetch(vec![Cont::bang(syn::parse_quote!(g::G))]);
    assert!(squash(out).starts_with("g::G!{@announce_format\"1\""));
    // Another version is an error that names both.
    let e =
        syn::parse2::<Input>(template_quote::quote! { @announce_format "2" [cb!] }).unwrap_err();
    assert!(
        e.to_string().contains("found `@announce_format \"2\"`")
            && e.to_string().contains("expected `@announce_format \"1\"`"),
        "{}",
        e
    );
}
