//! The public items of `announce::format`, `announce::check` and `announce::transform` are
//! reachable from a crate that does not depend on `announce-core`, which holds the code.
//!
//! The functions `callback` and `transformer` take and return `proc_macro2` streams, so
//! they are called here directly. The subcrate `derive` (src/lib.rs) uses them to define
//! `#[proc_macro]` functions, also with `announce` as its only link to the code.

use announce::check::{
    // Functions.
    checker,
    // Types.
    CheckInput,
};
use announce::format::{
    // Functions.
    callback,
    format_prefix,
    is_expression_position,
    redirect,
    // Types.
    Cont,
    ContList,
    Entry,
    Gather,
    Input,
    Meta,
    TypeLeak,
    // Constants.
    ANNOUNCE_FORMAT,
};
use announce::transform::{
    // Functions.
    signature_only,
    transformer,
};
use announce::type_leak;

use proc_macro2::TokenStream;
use syn::parse::ParseStream;
use syn::punctuated::Punctuated;
use syn::visit_mut::VisitMut;
use syn::Token;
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
    assert_eq!(squash(&input.rest), "RESTtokens");
    assert_eq!(
        input.rest_as::<TokenStream>().unwrap().to_string(),
        "REST tokens"
    );

    let entry: &Entry = &input.entries[0];
    assert!(entry.find_meta("check").is_some());
    assert!(entry.mock().is_some());
    assert_eq!(entry.owned_attrs(), ["my_lib"]);
    assert!(entry.owned_attributes().unwrap().is_empty());
    assert!(entry.type_leak().unwrap().is_none());
    let meta: &Meta = entry.find_meta("info").unwrap();
    let pairs = meta
        .parse_args_with(Punctuated::<syn::MetaNameValue, Token![,]>::parse_terminated)
        .unwrap();
    assert_eq!(pairs.len(), 1);
    let args: TokenStream = meta
        .parse_args_with(|input: ParseStream| input.parse())
        .unwrap();
    assert_eq!(squash(args), "k=v");
    assert!(matches!(entry.item().unwrap(), syn::Item::Trait(_)));
    assert!(entry.item_without_owned_attrs().is_ok());
    // Without a table, `item_resolved` is the item without the owned attributes.
    assert_eq!(
        squash(entry.item_resolved().unwrap()),
        squash(entry.item_without_owned_attrs().unwrap())
    );
    assert_eq!(input.entries_in_order().count(), 1);

    let a = Cont::bang(syn::parse_quote!(a::F<u8>));
    assert_eq!(squash(a.to_token_stream()), "a::F!");
    let d = Cont::derive(syn::parse_quote!(a::D));
    assert_eq!(squash(d.path()), "a::D");
    let list: ContList = [a.clone(), d].into_iter().collect();
    assert_eq!(list.0.len(), 2);
    assert!(input.entry_for(&a).is_some());
    let out = ContList(vec![a.clone()]).invoke(TokenStream::new());
    assert!(squash(out).starts_with("a::F!{@announce_format\"2\"[a::F!]"));
    let out = ContList(vec![a.clone()])
        .invoke_with_options(Some(&syn::parse_quote!(expr)), TokenStream::new());
    assert!(squash(out).contains("(expr)"));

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
    assert!(redirect(invoked, &syn::parse_quote!(::x::Y)).is_some());
    assert!(redirect(TokenStream::new(), &syn::parse_quote!(::x::Y)).is_none());
}

#[test]
fn checks_and_attributes() {
    // `checker` answers the query and runs the check, in one call. The query is what
    // `#[announce(me(a, b), next)]` sends to `me!`: the options in REST give the arguments.
    let query: TokenStream = syn::parse_quote! {
        [ me!, next!, ::announce::__private::finish! ] S! => [] { struct S { #[my_lib(skip)] a: u8 } }
        { [1u64; attr (me(a, b), next)] }
    };
    let mut ran = 0;
    let out = checker(
        query.clone(),
        &[syn::parse_quote!(my_lib)],
        |c: &mut CheckInput| {
            ran += 1;
            assert_eq!(squash(&c.args), "a,b");
            assert_eq!(c.owned_attributes().len(), 1);
            Ok(syn::parse_quote! { pub const RAN: u8 = 1; })
        },
    );
    assert_eq!(ran, 1);
    // What the check emits comes first, then the call of the next check, which has the names.
    let out = squash(out);
    assert!(out.starts_with("pubconstRAN:u8=1;next!{@announce_format\"2\"[next!,"));
    assert!(out.contains("attrs(my_lib)"));
    // The error of the check does not stop the query.
    let err = squash(checker(query.clone(), &[], |_| {
        Err(syn::Error::new(proc_macro2::Span::call_site(), "refused"))
    }));
    assert!(err.starts_with("::core::compile_error!") && err.contains("refused"));
    assert!(err.contains("next!{@announce_format\"2\"[next!,"));
    // A call that is not the query is an error, and the check does not run.
    let not_query = squash(checker(syn::parse_quote! { (a), struct S; }, &[], |_| {
        unreachable!("nothing but the query is run")
    }));
    assert!(not_query.contains("compile_error") && not_query.contains("attributequery"));

    // By hand: the query as an `Input`.
    let query: &Input = &syn::parse2(query).unwrap();
    assert!(query.is_attrs_query());
    assert_eq!(query.list.0.len(), 3);
    assert_eq!(query.entries.len(), 1);
    assert!(
        squash(query.answer(&[syn::parse_quote!(my_lib)])).starts_with(
            "next!{@announce_format\"2\"[next!,::announce::__private::finish!]S!=>[attrs(my_lib),]"
        )
    );
    // A callback and a transformer refuse the query.
    let refused = squash(callback(
        syn::parse_quote! { [ me!, ::announce::__private::finish! ] S! => [] { struct S; } },
        |_| unreachable!(),
    ));
    assert!(refused.contains("compile_error") && refused.contains("attributequery"));

    // The owned names and attributes of an item, through `CheckInput` and `Entry`.
    let attributes: [syn::Ident; 1] = [syn::parse_quote!(my_lib)];
    let mut found = 0;
    checker(
        syn::parse_quote! {
            [ me!, ::announce::__private::finish! ]
            S! => [] { struct S { #[my_lib(skip)] a: u8, #[other] b: u8 } }
            { [1u64; attr (me)] }
        },
        &attributes,
        |c| {
            assert_eq!(c.owned_attrs, attributes);
            let owned = c.owned_attributes();
            found = owned.len();
            assert!(owned[0].path().is_ident("my_lib"));
            Ok(TokenStream::new())
        },
    );
    assert_eq!(found, 1);
    let input: Input = syn::parse_quote! {
        [cb!] a::S! => [attrs(my_lib)] { struct S { #[my_lib(skip)] a: u8, #[other] b: u8 } }
    };
    let entry = &input.entries[0];
    assert_eq!(entry.owned_attrs(), attributes);
    let owned = entry.owned_attributes().unwrap();
    assert_eq!(owned.len(), 1);
    assert!(owned[0].path().is_ident("my_lib"));
    assert_eq!(
        squash(entry.item_without_owned_attrs().unwrap()),
        "structS{a:u8,#[other]b:u8}"
    );
}

#[test]
fn type_leak_and_transformers() {
    let item: syn::ItemStruct = syn::parse_quote! { pub struct S { a: Local, b: u8 } };
    let mut leaker = type_leak::Leaker::with_rule(type_leak::Rules::new().primitive());
    let context = leaker.intern_struct(&item);
    let referrer = leaker.into_referrer();

    // `TypeLeak`: build, write as META, read back, and use type-leak's API on its fields.
    let tl = TypeLeak::new(syn::parse_quote!(::my::__repeater), 7, context, referrer);
    let back: TypeLeak = syn::parse2(tl.meta()).unwrap();
    assert_eq!(back.id, 7);
    // The visitor of the `Referrer` writes the entries, `complete_args` the use site's arguments.
    // `finish()` comes after the visit.
    let projection = &back.projection();
    let referrer = back.referrer.clone();
    let mut applied = syn::Item::Struct(item.clone());
    referrer
        .visitor(back.context, projection)
        .visit_item_mut(&mut applied);
    assert!(
        squash(&applied).contains("as::my::__repeater::Repeater"),
        "{}",
        squash(&applied)
    );
    let mut at = applied.clone();
    let mut substitute = referrer
        .complete_args(back.context, &[], projection)
        .unwrap();
    substitute.visit_item_mut(&mut at);
    assert_eq!(squash(&at), squash(&applied));
    referrer.finish().unwrap();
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
fn announce_format_prefix() {
    assert_eq!(ANNOUNCE_FORMAT, "2");
    assert_eq!(squash(format_prefix()), "@announce_format\"2\"");
    let by_hand: Input = syn::parse_quote! { [cb!] a::F! => [] { struct F; } };
    assert_eq!(by_hand.format, None);
    let prefixed: Input =
        syn::parse_quote! { @announce_format "2" [cb!] a::F! => [] { struct F; } };
    assert_eq!(prefixed.format.as_deref(), Some(ANNOUNCE_FORMAT));
    // Everything that the helpers emit starts with the prefix.
    let out = prefixed.fetch(vec![Cont::bang(syn::parse_quote!(g::G))]);
    assert!(squash(out).starts_with("g::G!{@announce_format\"2\""));
    // Another version is an error that names both.
    let e =
        syn::parse2::<Input>(template_quote::quote! { @announce_format "1" [cb!] }).unwrap_err();
    assert!(
        e.to_string().contains("found `@announce_format \"1\"`")
            && e.to_string().contains("expected `@announce_format \"2\"`"),
        "{}",
        e
    );
}
