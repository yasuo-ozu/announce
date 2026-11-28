# Changelog

## 0.3.0 (unreleased)

### Added

- `announce::format::TypeLeak::resolve()` and `announce::format::Entry::same_context_check()`, for
  a callback that copies the parts that no repeater can carry (the errors of the `type_leak(..)`
  table) as written, which resolve in the item's module only. `resolve` visits an item with a clone
  of the table's `referrer` and returns `Referrer::finish()`: the entries go through the repeater
  also when there are errors, and the parts of the errors stay as written. `same_context_check`
  takes those errors and emits a check that compiles only where the call expands in the module of
  the definition (a `macro_rules!` does not change that; function bodies and blocks of the module
  count as the module, a submodule does not, also one with `use super::*`), and reports each
  error elsewhere: one error for each distinct error, at its tokens in the definition, in
  type-leak's words (the texts need Rust 1.78, `#[diagnostic::on_unimplemented]`; 1.85 shortens
  the error). The check is a `const _` item: put it beside an `impl`, not in it. It names only
  items of the repeater module, so it needs no path to `announce`: `define_repeater!` adds hidden
  items to the module (a probe, the type of a module, a hash of a module path, `module_path!`), and
  a definition with a `repeater` and errors in its table gets a private marker next to it, which
  answers with the hash of its module.
- `announce::format::Entry::item_resolved()`, the item as a callback emits it: without the owned
  attributes, and written through its `type_leak(..)` table (an error for type-leak's errors), or as
  written where it has none.
- `#[announce]` emits type-leak's check (`Referrer::assertions()`) that the primitive names a
  callback copies as written (`u8`) are the primitives in the definition's module: a
  `struct u8;` there is an error at the definition. It also works in a crate on edition 2015.

### Changed

- An error in the options of `#[announce]` keeps the item, so its uses compile and the error is
  the only one, where 0.2.0 dropped the item and its uses failed too. With `mock = ..` or
  `emit_item = false` the item is not emitted, as before.
- announce requires announce-macros and announce-core of its own version exactly (`=0.3.0`),
  and so does announce-macros for announce-core. The code that announce-core writes calls
  hidden items of announce, which may change in any release, so a lock file can no longer
  mix two releases (a newer announce-core with an older announce).
- Breaking: the wire format is version 2 (`@announce_format "2"`, `ANNOUNCE_FORMAT`), and so is
  the encoding of the arguments of the runner (`__announce_format_version = "2"`). A call with
  another version, to a trampoline or to a macro of this version, is one error that names both
  versions. A trampoline of announce 0.2 that this version calls reports 0.2's "invalid
  trampoline input".
- A `mock` with `#[derive(..)]` (or a `cfg_attr` that has one) is an error at the derive, where
  rustc reported "cannot find type" twice: a mock is not emitted, so the derive's impls name nothing.
- The impls of the table of a `repeater` have `#[allow(non_local_definitions)]`, so an item with a
  `repeater` in a function body no longer warns (a crate with `deny(warnings)` builds).
- `#[announce]` on a `pub` item in a proc-macro crate no longer fails with "cannot export
  macro_rules! macros from a `proc-macro` crate type currently". There the trampoline is
  `pub(crate)`, as for a `pub(crate)` item, and elsewhere it is exported as before.
- The module of `define_repeater!` has `#[allow(missing_docs)]`, so a crate that denies
  `missing_docs` needs no wrapper around the call.
- A check or `meta = ..` entry with the bare name `mock`, `type_leak` or `attrs` is an error at the
  name: announce writes those elements in `META`, and its readers take them for its own. Write a
  path, such as `my_lib::mock`.
- An item made by a `macro_rules!` keeps the invisible groups of its fragments, with a check,
  with another attribute after `#[announce]`, or with nothing after it, so `&'static $t` with
  `$t` = `dyn A + B` no longer fails with "ambiguous `+`" in the copy of a callback. The copies
  that callbacks get, and the item that goes through the checks, have parentheses for such a trait
  object and for an operand (`$e * 3` with `$e` = `1 + 2`), and for no other type.
- Breaking: announce builds on type-leak 0.10, and `announce::type_leak` is that crate, where 0.2.0
  used type-leak 0.8. Its errors are `ErrorItem`s with the `syntax` that they are about, a `Reason`
  and typed `Assumption`s (`NotInternableError` is gone). `Leaker::intern_*` return the `ContextId`
  and not a `Result`, and take no `allow_self`. `LeakerConfig` is `Rules`, which
  `Leaker::with_rule(rules)` takes (`Leaker::from_config(config)` before), and the field
  `Leaker::check_values` replaces `LeakerConfig::check_values()`. `Leaker::into_referrer()`
  (`Leaker::finish()` before) is the way to the `Referrer`: the entries and the errors that
  remain. A `Referrer` vouches for what a rule vouches for (`Referrer::assume(rule)`), and reports
  the errors that a copy writes with `Referrer::finish()`, which a macro calls after its visit:
  dropping a `Referrer` that a visit has used, with an error that the copy writes and no
  `finish()`, panics. The entries are `Referrer::iter()` (`Referrer::has_context(id)` tells
  whether a context is the `Referrer`'s; there are no required and optional entries: an absolute
  path of another crate is an entry unless the rules say `external_crates()`, which announce
  does), and `Referrer::entry_args`, `RepeaterSlots` and `UseSite` are `Projection` and
  `Referrer::complete_args`. A callback must link the same type-leak to read the META.
- Breaking: `define_repeater!` takes the path of a module of the crate, `crate::__repeater` (or
  `crate::detail::__repeater` where it is in `pub mod detail`; `$crate::..` is accepted too), and
  not a visibility and a name: `define_repeater!(pub Repeater)` is an error, whose message shows
  the new form. The repeater is a module now (type-leak's `repeater_definition(&path)`): 17 traits
  `Repeater0` .. `Repeater16` and a macro `NAME_proj!`, with `NAME` the name of the module. The
  module is always `pub`. `#[macro_export]` puts the macro at the root of the crate, whatever the
  path of the module, so two repeaters in one crate need different names (`__repeater` and
  `__other_repeater`). A callback in another crate calls `$crate::NAME_proj!(..)`; it needs no more
  than the path of the module. `#[announce(repeater = crate::__repeater)]` names the module, and
  an error says so for a path that is no module of this crate (no `crate::` or `$crate::`, only
  `crate`, or with arguments).
- `define_repeater!` checks that its path is the module where it is called. type-leak's
  `repeater_definition` writes the check, a hidden `const _` inside the module. A wrong path
  (`mod other { define_repeater!(crate::detail::__repeater); }`) is an error at the call: E0433 at
  the path, or a mismatch of types for the path of another repeater module. A path that is not a
  module path of the crate (a leading `::`, a first name other than `crate` or `$crate`, only
  `crate`, or arguments) is type-leak's error at the path.
- A crate that defines a repeater with `define_repeater!` and also copies its own announced items
  (a callback in the same crate, `Entry::item_resolved`) hits the deny-by-default lint
  `macro_expanded_macro_exports_accessed_by_absolute_paths`, because a proc macro writes the macro
  `NAME_proj!` and the copies call it by an absolute path. It needs
  `#![allow(macro_expanded_macro_exports_accessed_by_absolute_paths)]` at its crate root: an
  `#[allow]` on an item does not work.
- Breaking: the `referrer` of the `type_leak(..)` META is the `Referrer` of type-leak with its
  errors, in its token format 17. type-leak 0.8, which 0.2.0 used, has 14 (15 from 0.8.3), so the
  two versions of announce cannot read each other's META. The shape of the element is that of
  0.2.0: `type_leak(repeater = .., id = .., context = .., referrer = [..])`.
- Breaking: with a `repeater`, the errors of type-leak are not reported at the definition any
  more, and `#[announce]` no longer rewords them. The part is copied as written, and the errors
  travel in the META. The consumer reports them, in type-leak's own words, at their tokens in
  the definition (`Entry::item_resolved`, which visits the item and ends with
  `Referrer::finish()`: an error for the errors that its copy writes), or accepts them
  (`Referrer::assume` on `TypeLeak::referrer`). This covers a relative trait path, a relative value path, a type
  with `'_`, a prelude name in a bound or value, a bound cycle, a relative macro in an array
  length, the type of a const parameter, and a method lifetime that only a relative type keeps.
  A definition with only such errors compiles. Without a `repeater` nothing is carried: every
  one of them is an error at the definition, in type-leak's own words and at its own tokens
  (`Self` in a type alias too, which takes no `repeater`), reported at once with announce's own
  errors below.
- Breaking: `allow_std_prelude = true` accepts type-leak's prelude (`Rules::prelude()`), and also
  `TryFrom`, `TryInto` and `FromIterator`, which type-leak leaves out on purpose: they are in the
  2021 prelude, so a copy in a crate of edition 2015 or 2018 cannot resolve them. 0.2 accepted
  them, and announce keeps them. A bare `Sized` bound needs `allow_std_prelude = true` like the
  other prelude traits (`?Sized` needs nothing). 0.2 accepted it. It is now an error of
  type-leak (`use absolute path: 'Sized'`, with `::core::marker::Sized` to write instead): an
  error at the definition without a `repeater`, and in the `referrer` of the META, for the
  consumer, with one (the definition compiles, and `Entry::item_resolved()` reports it). Write
  the absolute path.
- Breaking: the errors at the definition are type-leak's own (the errors of the `Referrer`, as
  `Referrer::finish()` gives them), at its own tokens. With a `repeater` there are none: a const
  parameter of a type that is not a primitive (`const N: Size`) is no `EncodeError` of an entry
  without an impl any more, but an error of type-leak (`Reason::ConstWithoutSlot`) at each type
  that uses the parameter, which travels in the table like the others. announce has an error of
  its own: without a `repeater` (a type alias takes none), an item with types that need one gets
  one error at each such type (once for the same text), with the `announce:` prefix, the reason
  and the hint to define a repeater (``announce: `Local` is relative to this crate, so it may not
  resolve where a callback copies the item: write it with an absolute path, or add `repeater =
  crate::__repeater` to the `#[announce]` (define the module with
  `announce::define_repeater!(crate::__repeater)`)``; a type alias is told to write the type with
  an absolute path), reported with the errors of type-leak. Before, there was one error at the
  first such type, which gave the number of them (`(2 such types)`) and did not list them. A
  `Self` that no item declares (`type A = Self;`) is no error of type-leak: rustc reports it
  where the alias is written.
- A `Self` next to an elided lifetime that a path hides is no error at a definition without a
  `repeater`: `T: Fn(Iter<u8>, Self) -> &u8` in an item with a lifetime parameter, which 0.2.0
  rejected (`use absolute path: 'Self'`). Callbacks copy `Self` as written, which compiles, and
  the definition reports the errors that `Entry::item_resolved` would. With a `repeater` the table
  has type-leak's error for it (`T: Fn(&u8, Self) -> Ref<u8>` too), as a copy that writes the
  item's type for `Self` adds a lifetime to the inputs (E0106): `Entry::item_resolved` does not
  count it, and a callback that writes the type with `Visitor::with_self` gets the lifetime named
  (`for<'r> Fn(&'r u8, Self) -> Ref<'r, u8>`), or the error from `finish()`.
- announce vouches for two things that type-leak asks, as it assumed before: a path in the output
  that a copy writes as written hides no lifetime (`Assumption::NoLifetimes`, E0106 in the copy
  if it does), so `-> ::p::Wrap<u8>` is no error; and a name alone in generic arguments (`Item`
  in `T: ::core::convert::AsRef<Item>`) is a type (`Rules::bare_types()`), where type-leak cannot
  leak the type that holds it.
- Breaking: the impls of the repeater are for `()` where the entry needs no `Self`:
  `impl<..> __repeater::Repeater9<ARGS, KEY> for ()`, in the one of the 17 traits that a hash of
  the `KEY` chooses. An entry that names `Self` (`Local<Self>`, `Local<Self::A>`) is no longer an
  error, except in a `mock`: a mock is not emitted, so an impl that names the item would name
  nothing. There it is an error at that type: write the type with an absolute path
  (`crate::Wrap<Self>`). For a `pub` struct, enum or union its impl is for `()` too, and writes
  the item's type for `Self` (type-leak's `SelfRequirement::Public`). For another struct, enum or
  union it is for the item itself, and for a trait for any implementor of the trait.
  `Entry::item_resolved` writes each entry as a call of the macro of the module,
  `$crate::__repeater_proj!(D0 D1 D2 D3 HOST KEY (ARGS))`, which expands to
  `<HOST as $crate::__repeater::RepeaterN<ARGS, KEY>>::Type`. `HOST` is `()` where the impl is for
  `()`, else `Self`, so a default of a type parameter of a struct, an enum or a union needs no
  rewrite (rustc has no `Self` there: announce wrote `()` itself before). The host `Self` holds
  where `Self` is the definer's type; a copy in another crate is another type, so a callback writes
  the definer's type for `Self` with type-leak's `Visitor::with_self` on the table. A `pub` item
  needs that only for a bound that names `Self`.
- The meaning of an absolute path is unchanged: `::std::vec::Vec<u8>` and `::other::X` are
  written as they are. Where one has a relative type in it, the whole absolute type is the entry
  (`::std::vec::Vec<Local>`), as it was one of the entries before.
- Breaking: the traits of the repeater have the const parameter `KEY: u128`
  (`Projection::key(entry)`), where there was `ID: u64` and `NTH: usize`, and slots for the const
  generics of primitive types. The impls of `#[announce]` write it; a repeater from
  `define_repeater!` of 0.2 must be defined again, and a callback that wrote `Repeater<ARGS, ID,
  NTH>` by hand must use `type_leak::Projection::of` or `Referrer::visitor`.
- Breaking: `announce::format::TypeLeak` is the parsed `type_leak(..)` META. It has the fields
  `projection: Projection` (the path of the repeater module and the `id`), `context: ContextId`
  and `referrer: Referrer`, and `TypeLeak::new(projection, context, referrer)`
  (`new(repeater, id, referrer, context)` before). The projection is
  `type_leak::Projection::new(path, id)`, and it replaces the fields `repeater` and `id`.
  `TypeLeak` has no methods for the errors or for applying: use type-leak's API on `referrer`
  (`errors()`, `assume(..)`, then `Referrer::visitor` and `Referrer::complete_args` for a use
  site, then `finish()`), or `Entry::item_resolved`, which visits a copy of the item, ends with
  `finish()?` and so reports the errors that the copy writes, all at once. Removed: `types()`,
  `lookup()`, `slots()`, `entry_args()`, `projection(ix, args)`, `apply`, `try_apply` and
  `try_apply_at(item, &UseSite)`.
- Breaking: `announce::helper::leak` (`StableReferrer`, `normalize_crate`) is removed. With a
  `repeater`, `Entry::item_resolved` and the `type_leak(..)` META do this. type-leak's `Referrer`
  is available through `announce::type_leak`.
- The messages of type-leak are no longer reworded by announce (no more "the table" for "the
  Referrer", no `crate::` for its example crate `::my_crate`): they are seen as they are, at the
  definition or by the consumer.
- The default of an associated const of a trait is read, and the bodies of provided methods are
  still not: `const N: usize = ::core::mem::size_of::<Local>();` carries `Local` with a
  `repeater` (and is an error without one, like any relative type), and a relative macro in it
  is an error. `None`, `Some`, `Ok`, `Err` and `drop` in it are names of the std prelude:
  relative paths, unless `allow_std_prelude = true`.
- A value path that starts with a primitive type (`u8::MAX`) is fine with `allow_primitive`, the
  default. The value of an attribute (`#[name = Wrap]`), which type-leak reads, is a relative
  value path, an error of type-leak: at the definition without a `repeater`, for the consumer
  with one.
- A trait object (`dyn Base`) and the constants inside a type (`[u8; N]`, `Wrap<{ N }>`) are
  carried with the type by a `repeater`, instead of being errors for their trait or value path;
  without a `repeater` they are relative types. Trait paths in bounds and `impl Trait`, and value
  paths in discriminants, const defaults and the const arguments of a bound, are errors of
  type-leak: reported at the definition without a `repeater`, by the consumer with one.
- `Entry::type_leak()` is `None` for a definition without a `repeater`, which has no such
  element (`item_resolved()` then gives the item as written). `Entry::type_leak()` (and
  `item_resolved()`) read only the bare `type_leak(..)` element. A user
  check or `meta =` with the same last segment (`my::type_leak(1)`) is no longer taken for it.
  `Entry::find_meta` still compares the last segment.
- A value path names a const parameter only where the parameter is in scope: the const
  parameter `N` of a method no longer lets `const M: usize = N;` of the trait pass (an error of
  type-leak).
- Breaking: `TypeLeak::from_kv` is removed. `TypeLeak` implements `syn::parse::Parse` for the
  `type_leak(..)` META element instead (`Entry::type_leak()` is unchanged).
- Breaking: `KvArgs` and `Meta::kv()` are removed. Parse `key = value` args with your own
  `syn::parse::Parse` impl, through `Meta::parse_args_with`.
- Breaking: `announce::machinery::Check` is now another name for `announce::format::Meta`: one
  type for a check or `meta = ..` entry of `#[announce(..)]` and for an element of `META`. It has
  the same fields (`path`, `args`) and the same `ToTokens` as before. As they are one type, a trait
  cannot be implemented for both.
- Breaking: `announce::helper` is gone. `announce::format` has `ANNOUNCE_FORMAT`,
  `format_prefix`, `Input`, `Gather`, `Entry`, `Meta`, `Cont`, `ContList`,
  `TypeLeak`, `callback`, `redirect` and `is_expression_position`, and the description of the
  wire format, which was in the docs of `announce::helper::Input`. `announce::check` has `checker` (0.2.0's `check`),
  `CheckInput` and `CheckCall`, with the docs of the
  attribute query (`announce::helper::attrs`, which is gone). `announce::transform` has
  `transformer` and `signature_only`.
- Breaking: the attribute query that `#[announce(my_lib::check)]` sends to its checks is an
  ordinary `format::Input`, and `check::Query` is removed (it was in `announce::helper` in 0.2.0).
  There is no marker in the call. It has one entry for the item, `NAME! => [] { ITEM }`, and the
  state in REST:
  `a::check! { @announce_format "2" [ a::check!, b::check!, ::announce::__private::finish! ] NAME! => [] { ITEM } { [ RANDOM u64 ; attr ( OPTIONS ) ] } }`
  (the wire format stays "2"; `@__announce_attrs` is gone).
  - `Input::is_attrs_query()` tells the query from a callback call: the last element of its list
    is the `finish!` of announce (a path that ends with `__private::finish`).
    `format::callback` and `transform::transformer` report an error for a query, which only a
    check answers.
  - A check answers with `Input::answer(&owned)`: it adds one `attrs(name, ..)` element to the
    `META` of the entry (none for an empty slice) and calls the next element, like a transformer.
    `check::checker` does it for a proc-macro check, and `CheckCall::Query` holds an `Input`.
    `CheckCall` takes `(ARGS), ITEM` for the check itself, and anything else as an `Input`.
  - `finish!` reads the names from the `META` of the entry (`Entry::owned_attrs`), the item from
    the entry and the rest from REST. The trampoline and the checks' own calls are as before.
  - A `macro_rules!` check tells the two calls apart by the first token after the prefix, `[` for
    the query and `(` for its own input, and its query arm changes. The `META` of the entry is
    empty or ends with a comma, so the check writes its element and a comma after it:
    ```text
    (@announce_format "2" [ $($hp:ident)? $(:: $hs:ident)* ! , $($np:ident)? $(:: $ns:ident)* ! $(, $($rest:tt)*)? ] $key:ident ! => [ $($meta:tt)* ] { $($item:tt)* } $state:tt) => {
        $($np)? $(:: $ns)* ! { @announce_format "2" [ $($np)? $(:: $ns)* ! $(, $($rest)*)? ] $key ! => [ $($meta)* attrs(my_lib), ] { $($item)* } $state }
    };
    ```
    A check that owns no names writes `[ $($meta)* ]`.
- Breaking: `OwnedAttrs` is no longer public. The names are `Ident`s now:
  - `Input::answer`, which replaces `Query::answer`, takes the names as `&[Ident]`
    (`q.answer(&[syn::parse_quote!(my_lib)])`), where 0.2.0's `Query::answer` took an
    `OwnedAttrs`.
  - `Entry::owned_attrs()` returns a `Vec<Ident>`, the names of the `attrs(..)` element.
  - The new `Entry::owned_attributes()` gives the owned attributes of the item, in source order.
    Where 0.2.0 wrote `entry.owned_attrs().find(&item)`, write `entry.owned_attributes()?`.
  - `CheckInput::owned` (an `OwnedAttrs`) is `CheckInput::owned_attrs`, a `Vec<Ident>` of the
    names that the check owns, in the order given to `checker`. `CheckInput::owned_attributes()`
    still gives the owned attributes of the item, in source order. The new
    `CheckInput::owns(attr)` tests one attribute, where 0.2.0 code wrote `input.owned.owns(attr)`.
  - What a name matches is in the docs of `announce::check`.
- Breaking: `check::checker` takes the names of the attributes it owns as `&[Ident]`
  (`&[syn::parse_quote!(my_lib)]`), where 0.2.0's `announce::helper::check` took `&[&str]`. A name
  that is not an identifier (`"a²"`) can no longer reach it and panic.
- A `$` in the META of a trampoline no longer breaks the macro. The META is escaped like the item
  is: a `meta = my_lib::p($r:expr)` of the author, and a `$` in an error of type-leak in the
  `type_leak(..)` of an item with a `repeater`, come out as written. Before, they were read as
  variables of the generated macro: it did not compile, or, where it binds the name itself
  (`$r`), it replaced the name silently.
- The code that `#[announce]` generates no longer warns for a `#[deprecated]` item, so a crate
  with `#![deny(warnings)]` builds. The `Announce` impl and the impls of the table of a
  `repeater` have `#[allow(deprecated)]`, and the `Announce` impl of a struct, enum or union
  has `#[allow(single_use_lifetimes)]` too.
- `emit_item` merges, and never conflicts: when several announcements of one item are merged it
  is `false` if any of them says `false`, in either order. 0.2.0 made `emit_item = true` with
  `emit_item = false` an error, but only in one order: in the other the item was dropped silently,
  as the merged options print `emit_item = false` only.
- A derive step without a name (`[Tr!, #[derive(p::X)], cb!]`) gets the name
  `name_the_attribute_step_of_Tr_<hex>`. A trampoline has one such name, so two of these steps
  of `Tr!` in one module collide, and rustc's error (E0428) now shows the name, which says what
  to do: give each step a name. A list that `announce::format` builds names its steps itself.
- A `mock` is compiled in place, in an anonymous `const _` block, instead of in a hidden module
  with `use super::*`. Its names now resolve as at the item: `super::`, `self::`, private items
  and the local items of a function body work. Nothing can name the mock, as before.
- Breaking: an option that is given twice in one `#[announce(..)]` with different values is an
  error at the second key (``announce: `macro_name` is given twice, with different values``).
  Before, the last value won silently: `emit_item = false, emit_item = true` emitted the item. The
  same value twice is one option, so a macro that adds an option need not check that it is there.
  `meta` and the checks may repeat.
- Every error in the options of one `#[announce(..)]` is reported at once, each at its own tokens,
  where 0.2.0 reported the first only.
- Breaking: the option `crate = path` of `#[announce]` is `announce = path` (`Options::krate` and
  `Options::krate()` are `Options::announce` and `Options::announce()`). `crate = ..` is an error at
  the key (``announce: `crate = ..` is renamed: write `announce = ..` ``). The `Cargo.toml` of the
  crate being compiled is no longer scanned for a renamed `announce` dependency, so without the
  option the generated code names `::announce`. A crate that renames the dependency
  (`ann = { package = "announce" }`), or a macro crate that re-exports `announce`, writes the path on
  the topmost `#[announce]`. To migrate, `#[announce(crate = ::x::announce)]` becomes
  `#[announce(announce = ::x::announce)]`, and an `#[announce]` that relied on the scan gets
  `announce = ::ann`; it fails with E0433 ("cannot find `announce` in the list of imported crates")
  until it has the option.
- Reading the `type_leak(..)` META of an older announce: the error names what is missing
  (`context`, `referrer` or both), and a META of announce 0.2 gets an error that names announce
  (before, type-leak's "incompatible type-leak").
- The docs on docs.rs show which items need the feature `proc-macro-api` (announce) or `std`
  (announce-std).

### Removed

- `announce::helper::check_type` and `check_trait`. To get the error "`X` is not announced" for
  an item without `#[announce]`, write the bound `X: announce::Announce` yourself.
- `announce::helper::callback!` and `transformer!`, the macros that kept 0.1 working, and
  `announce::helper::__private`, which only they used. Call the functions
  `announce::format::callback` and `announce::transform::transformer` from a `#[proc_macro]`
  function you write.
- `announce::helper::Entry::has_check` (use `find_meta(name).is_some()`) and
  `announce::helper::Meta::name_values` (use `parse_args_with` with your own parser).
- `announce::helper::type_leak`. Use `announce::type_leak` (a crate that depends on
  `announce-core` alone adds `type-leak` itself).
- These are not public any more: `announce::helper::gensym`, `payload` and `remove_attributes`,
  `ContList::name_dummies`, `Input::option_items`, `newest` and `forward_transformed`, and
  `CheckInput::with_owned`. `OwnedAttrs` is no longer public (see Changed).
- `announce::machinery::finish`, `try_finish` and `SINGLE_COPY_THRESHOLD`. `finish` is the code
  behind the hidden `finish!` macro, which a library does not call. `layout = auto` holds an item
  once when it has more than 300 tokens with its `META`.

### announce-std

- The mocks are generated at build time, for the compiling rustc, from a list of std
  traits that is read from std's own source. A trait or a method that the compiler does
  not have is left out of the mock. The `announce_std_rust_1_N` cfgs and the `rustversion`
  build dependency are gone.
- The list is `std-traits.txt`. The dev tool `tools/gen-std` writes it
  (`cargo run --manifest-path tools/gen-std/Cargo.toml --target-dir target/gen-std`). It
  replaces the Python generator `tools/gen_std.py`, which copied the traits from
  newer-type-std.
- `BuildHasher::hash_one` is mocked from Rust 1.71, where it became stable.
- `ToOwned::clone_into` is mocked from Rust 1.63, where it became stable. It was in the
  mock on every compiler before.
- The docs of `clone`, `cmp`, `default` and `marker` were empty on rustc 1.94 and later (so on
  docs.rs), and `fmt::Debug` and `hash::Hash` were missing: the glob re-export of the
  derive-named traits pointed to a hidden module. The trampolines (`Clone!`, `Iterator!`, ...)
  are now documented as macros, with the mock's docs.

## 0.2.0

### Merging

- Several announcements of one item make one trampoline, one `Announce` impl and one
  `META`, instead of failing with E0252 and E0119, for every kind of item, for `#[announce]`
  and for macros that announce what they produce (`announce::machinery::announce` too).
- The first `#[announce]` on an item puts a hidden attribute macro, the runner
  (`announce::__private::__announce_runner`), last among its attributes. The other
  announcements merge their options into it, in the order rustc expands them, and the
  runner makes the trampoline after every other macro on the item. So callbacks see the item
  after the other attribute macros have run, and without the derives that have expanded.
- An item that has no other attribute that could expand is announced at once, with no
  runner: one expansion, as before. `///` documentation, `#[repr(..)]`, `#[allow(..)]` and
  the other built-in attributes that a macro cannot be do not count, and nor do the
  attributes that the checks of the announcement own. `#[announce]` reads the attributes of
  the item for this, and moves the ones its checks own below the runner; it removes no
  other.
- Options: checks and `meta` entries are united (the first announcement's first),
  `allow_primitive`, `allow_std_prelude` and `docs` are OR-ed, `crate` is the first's, and
  a `mock`, `repeater`, `layout` or `emit_item` that differs is one error with the item.
  Announcements merge only if they give the same trampoline name: the `macro_name`, else the
  name of the item (`#[announce] #[announce(macro_name = ParseAlt)] trait Parse {}` failed
  in 0.1 with E0119; it is now one error at the attribute that was expanded, and the item
  is kept).
- The runner is told by its name, never by the path `announce`: attributes of other crates
  that are named `announce` (`#[metrics::announce(level = 2)]`) are not touched, and a
  renamed import (`use announce::announce as ann; #[ann]`) is an announcement. A bare
  `#[announce]` is an attribute macro like any other, which rustc expands: ours if it is
  imported from `announce`, a foreign one if that is what the name means (it runs, as in
  `#[::announce::announce(..)] #[announce] struct S;`).
- The query of the checks runs once for an announcement, also when announcements merge. An
  attribute that a check owns can be in an item-level `#[cfg_attr(.., my_lib(..))]`.
- A macro that returns the item without its outer attributes drops the runner. The
  announcement that puts the runner on the item also emits a sentinel after the item, which
  fails at the definition then: `Announce` is not implemented for a struct, enum or union
  without generics, "cannot find macro" for the trampoline of anything else. Because of the
  sentinel, `mock` and `emit_item = false` have to be on the first announcement of such a
  struct, enum or union (on a later one they are one error with the item). The sentinel
  carries the `#[cfg]` of the item.
- An `#[announce]` with a qualified path (`#[::announce::announce]`, `#[x::announce]`) that a
  macro appends below the runner is one error, and is removed, instead of a second
  trampoline. A bare or renamed import put there is not seen.
- The arguments of the runner carry the version of their encoding
  (`__announce_format_version`). An item announced by two versions of the `announce` crate
  that disagree is one error that lists the versions. An `#[announce]` of announce 0.1 on
  the same item as one of this version is not merged (0.1 has no runner): it makes a second
  trampoline (E0252). Use one version of `announce` in every crate.

### Removed

- `#[derive(Announce)]` and `announce::machinery::derive_announce`, `try_derive_announce` and
  `derive_announce_with`. Write `#[announce]` instead, with the options as its arguments
  (the options of the helper attribute `#[announce(..)]`). A derive of a library cannot
  announce the item it is on any more, because a derive cannot change its item: the library
  asks its users for `#[announce]`, or provides an attribute macro that emits it. The trait
  `Announce` stays.

### Behaviour changes

- `mock = ..` and `emit_item = false` are options like the others. The announcement goes
  through the runner, and announcements below it are merged (they were lost). The macros
  below it now expand on the item before the runner drops it: a derive that implements a
  trait for the item fails with "cannot find type", where 0.1 dropped it silently with the
  item.
- `#[announce] #[cfg(..)]` with the cfg false emits nothing: the trampoline goes with the
  item (0.1 emitted a trampoline for a missing item).
- The message of the error for an item that is not announced (`diagnostic::on_unimplemented`
  of `Announce`, Rust 1.78 and later) is clearer: "`T` is not announced: its definition has
  no `#[announce]`".

### Added

- `announce::helper::callback` and `announce::helper::transformer`: plain functions that
  take a closure, like `announce::helper::check`. You write the `#[proc_macro]` function
  yourself and call them from it:

  ```rust
  #[proc_macro]
  pub fn my_callback(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
      announce::helper::callback(input.into(), |input| { /* Input -> syn::Result<TokenStream> */ })
          .into()
  }

  #[proc_macro]
  pub fn public_fields(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
      announce::helper::transformer(input.into(), |mut entry| { /* Entry -> syn::Result<Entry> */ })
          .into()
  }
  ```

  Both work on `proc_macro2` streams, so they can be tested without a proc-macro crate,
  and a `syn::Error` becomes a `compile_error!` as before.

### Changed

- The macros `announce::helper::callback!` and `announce::helper::transformer!` are kept
  for compatibility, but they are now thin wrappers that call the functions above, and
  they are hidden from the docs. Their syntax and behavior are unchanged, so crates that
  use them (flat_enum 0.2, for example) keep building; new code should call the
  functions. `announce::signature_only!` and the docs now use the functions.

### Wire format

- Every call that announce makes to the next element of a chain starts with
  `@announce_format "1"`, the version of the wire format, so that a macro of yours (a
  `macro_rules!` callback, check or transformer too) can tell that announce called it:
  `(@announce_format "1" $($rest:tt)*) => { .. }`. It is the first thing in the call,
  before `@__announce_self { .. }`, `@__announce_dollar { .. }`, `(OPTIONS)` and
  `[LIST]`. It covers what the trampolines emit (to the next element and to
  themselves, also in the dummy enum of a derive or attribute element), `Input::forward`,
  `fetch`, `gather` and `forward_transformed`, `ContList::invoke`, `redirect` (which
  moves the prefix of the payload to the front), the attribute query of the checks
  (`@announce_format "1" @__announce_attrs [..] { STATE }`, also `Query::answer`) and the
  call of a check at the definition (`@announce_format "1" (ARGS), ITEM`), the call of the
  sentinel of the runner (`NAME! { @announce_format "1" @__announce_exists }`; the arm of the
  trampoline and of the stand-in also takes the bare `NAME! { @__announce_exists }`), and
  what `announce::helper::callback`, `transformer` and the macros `callback!` and
  `transformer!` (which call them) emit. The version is
  `announce::helper::ANNOUNCE_FORMAT`; `announce::helper::format_prefix()` writes the
  prefix, and `Input::format` is the version a call came with.
  - Everything announce parses accepts the prefix (`Input`, `Query`, `CheckInput`,
    `CheckCall`, `check`, `finish!`, the trampolines), and a call without it, written by
    hand (`S! { [S!, cb!] }`), keeps working: with no prefix there is no version, and
    none is checked (no error, no warning). Only a version that is given and is not ours
    is an error. A call with another version (`@announce_format "2"`) is one compile
    error that names both versions; a trampoline, a `macro_rules!`, can only say which
    version it takes.
  - **Wire-format change.** A `macro_rules!` callback, check or transformer written
    for 0.1.x matches the old shape (`([$($list:tt)*] ..)`, `(@__announce_attrs ..)`,
    `(($($args:tt)*), $($item:tt)*)`) and does not match any more: put
    `@announce_format "1"` before the old pattern (and in the calls it forwards), or
    `$(@announce_format "1")?` to take both. The versions of announce in a chain must
    match, in both directions. A trampoline made by 0.1.x has no arm for the prefix: a
    call that this version makes to it (`Input::fetch` or `gather`, `ContList::invoke`,
    `redirect`, a hand-written call with the prefix) reaches its catch-all, and rustc
    reports `announce: invalid trampoline input; expected `Item! { [Item!, next!, ..]
    .. }` ..` at the call. A callback or check that is built with the helpers of 0.1.x
    cannot read the calls of this version either: `Input` fails with "expected square
    brackets", and `check` with a `compile_error!` that says it expected
    `@__announce_attrs`. Calls without the prefix from 0.1.x helpers into trampolines
    of this version work (the prefix is optional there), but what those trampolines
    call next has it.
  - It is not `__announce_format_version`, the entry in the arguments of the runner
    attribute: that one versions the encoding of the arguments of an attribute, which
    the runners of two versions of announce compare when they meet on one item;
    `@announce_format` versions the calls between macros. The runner is not a call of a
    chain, so it has no `@announce_format`.
  - A trampoline has 44 to 54 more tokens (925 to 969 for a struct with one field, 2063
    to 2111 for a struct of 200 fields held once).

## 0.1.1

- `no_std` definers: `announce::helper`, `announce::machinery` and
  `announce::type_leak` are behind the new feature `proc-macro-api`, which is on by
  default. With `default-features = false`, `announce` has only the macros and the
  trait `Announce` and does not pull proc-macro2 and syn into the target graph, so a
  `#![no_std]` crate with `#[announce]` or `#[derive(Announce)]` builds for targets
  such as `x86_64-unknown-none`. `announce-std` uses `announce` this way.
- The minimum Rust version stays 1.57. `announce-core` caps `unicode-width` (needed by
  type-leak through safegraph) below 0.1.13: 0.1.14 needs Rust 1.66 and declares no
  `rust-version`, so a lock file made by a plain `cargo generate-lockfile` broke the
  build on Rust 1.57 to 1.65.
- An error for a std prelude name that cannot stay relative (`Option<Self::Out>` in an
  announced trait without `allow_std_prelude = true`) now says that the name is
  relative and to write `::core::option::Option<..>` or set `allow_std_prelude = true`,
  instead of "cannot be leaked as a whole".
- Docs of `announce::helper::Input`: a callback that mixes the received tokens with its
  own output must reuse the `self` token of the payload (E0424 otherwise).

## 0.1.0

Initial release: `#[announce]` and `#[derive(Announce)]` (trampolines for structs, enums,
unions, traits, type aliases and inline modules), checks and attributes of your own,
`meta`, the `repeater` option (types that are relative to the defining crate),
`announce::helper` and `announce::machinery` for callbacks and for proc-macro libraries,
`signature_only!`, and the `announce-std` crate.
