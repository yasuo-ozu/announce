#![doc = include_str!("../README.md")]
#![doc(html_logo_url = "https://raw.githubusercontent.com/yasuo-ozu/announce/main/logo.png")]
#![doc(html_favicon_url = "https://raw.githubusercontent.com/yasuo-ozu/announce/main/logo.png")]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

/// Makes an item readable by macros in any crate.
///
/// `#[announce]` keeps the item as written. Next to it, it emits a `macro_rules!` with the
/// item's name. This macro is the *trampoline*. When you call it, it passes the item, as
/// tokens, to a *callback* macro. The attribute works on a struct, enum, union, trait,
/// type alias and inline `mod`.
///
/// ```
/// # macro_rules! my_callback { ($($t:tt)*) => {}; }
/// # mod path { pub mod to {
/// #[announce::announce]
/// pub trait Greet { fn hi(&self) -> &'static str; }
/// # } }
///
/// // In any crate: pass the definition of `Greet` to `my_callback!`.
/// path::to::Greet! { [path::to::Greet!, my_callback!] REST }
/// ```
///
/// `my_callback!` receives the definition, and `REST` unchanged:
///
/// ```text
/// my_callback! {
///     @announce_format "2"
///     [my_callback!]
///     path::to::Greet! => [META] { pub trait Greet { fn hi(&self) -> &'static str; } }
///     REST
/// }
/// ```
///
/// `@announce_format "2"` is the version of the [wire format]. Announce starts every call it
/// makes with it. A call by hand needs none.
///
/// `META` lists what the definer attached, such as checks and `meta` entries. In the item,
/// `#[cfg]` is already evaluated in the defining crate, `crate::` reads `$crate::`, and doc
/// attributes are gone (see [Docs](#docs)). (A check gets the item before that: as written.)
///
/// Write callbacks with [`announce::format`]. To announce items that your own proc macro
/// builds, use [`announce::machinery`].
///
/// # Options
///
/// Options go in the attribute, separated by commas:
/// `#[announce(macro_name = Name, my_lib::check)]`. An option is given at most once in an
/// attribute (a second one is an error); `meta` and the checks may repeat.
///
/// - `macro_name = Ident`: the name of the trampoline. Default: the item's name. Set it
///   when a derive or attribute macro owns that name. The derive can then call the
///   trampoline with `announce::format::redirect`.
/// - `announce = path`: the path to the `announce` crate in generated code. Default:
///   `::announce`. A crate that renames the dependency (`ann = { package = "announce" }`
///   in `Cargo.toml`, so `announce = ::ann`) must set it, and so must a proc-macro library
///   that re-exports `announce` and whose users do not depend on it (`announce =
///   ::my_lib::announce`). `Cargo.toml` is not read.
/// - `meta = path(args)`: adds `path(args)` to `META`. It is never called. You can repeat
///   it. The bare names `mock`, `type_leak` and `attrs` are reserved: they are the elements
///   that announce writes in `META`. Write a path, such as `my_lib::mock`.
/// - `path` or `path(args)`, without `=`: a check. It runs at the definition, once, on the
///   item as written here, with the arguments `args` (none for a bare `path`). So its
///   `compile_error!` shows where the item is defined, not where it is used. A check is
///   also listed in `META`. The names reserved for `meta` are reserved here too. See
///   [Checks and attributes of your own](#checks-and-attributes-of-your-own).
/// - `mock = path`: the item stands in for the item at `path`. `announce-std` uses this
///   for std items. The item is not emitted. It is compiled in place, in an anonymous
///   `const _` block, so it is still type-checked, and its names resolve as written (`super::`,
///   private items, the local items of a function body), but nothing can name it. `META` gets
///   `mock(path)`. With a `repeater`, a relative type that names `Self` is an error (see
///   [Errors at the definition](#errors-at-the-definition)). A mock cannot have `#[derive]`, as
///   it is not emitted: below `#[announce]` it is an error at the derive (also in a `cfg_attr`),
///   and above it announce does not see it, as rustc expands it first and reports the missing
///   type.
/// - `repeater = crate::__repeater`: lets the item use types that do not resolve in other
///   crates. It names a module that [`define_repeater!`] defines. See
///   [Type context](#type-context).
/// - `allow_primitive = bool`: primitive types need no repeater
///   (`Rules::primitive` of type-leak). Default: `true`. The type of a
///   const parameter (`const N: u8`) is copied as written either way.
/// - `allow_std_prelude = bool`: bare names of the std prelude need no repeater
///   (`Rules::prelude` of type-leak). It also allows `TryFrom`, `TryInto` and `FromIterator`,
///   which are in the 2021 prelude only: a copy in a crate of edition 2015 or 2018 cannot resolve
///   them. Default: `false`.
/// - `emit_item = bool`: with `false`, emit only the trampoline, not the item.
///   Default: `true`. See [Inline modules](#inline-modules).
/// - `layout = auto | single | direct` (advanced): how the trampoline holds the item.
///   Default: `auto`. See [Size and recursion](#size-and-recursion).
/// - `docs = bool`: with `true`, the item that callbacks receive keeps its doc
///   attributes. Default: `false`. See [Docs](#docs).
///
/// # Several announcements on one item
///
/// An item can have more than one `#[announce(..)]`: yours, and ones that a macro emits on
/// the items it produces. They are **merged**: one trampoline, one `Announce` impl and one
/// `META` with everything they attached.
///
/// ```
/// #[announce::announce(meta = a::info)]
/// #[announce::announce(meta = b::info)] // One trampoline. `META` has both.
/// pub struct S(pub u8);
/// ```
///
/// - **The runner.** The first `#[announce]` adds a hidden attribute, the *runner*, as the
///   last attribute of the item. It expands after every other attribute macro and derive
///   on the item, and then makes the trampoline. So callbacks get the item as the other
///   macros left it, without its `#[derive(..)]`. A later `#[announce(..)]` merges its
///   options into the runner.
/// - **Merging.** Announce adds up the checks and `meta` entries, without duplicates. Each
///   announcement runs its checks when it expands, but not one that an announcement above
///   listed too (the same tokens): that one ran already, and runs once. `allow_primitive`, `allow_std_prelude` and `docs` are
///   on if any announcement turns them on. `emit_item` is off if any announcement turns it off.
///   `announce` is the first announcement's, else the other's. `mock`, `repeater` and `layout`
///   take the value that is set. Two different values are an error. So are two different names
///   of the trampoline: one item has one trampoline.
/// - **`announce = ..`** goes on the first announcement, the topmost `#[announce]`, because it
///   writes the runner. A crate that reaches `announce` only through a re-export needs it
///   there, or on every announcement. On a later one alone, the path does not resolve
///   (E0433).
/// - **`mock` and `emit_item = false`** drop the item at the end, after the macros below
///   `#[announce]` have expanded on it. A derive that implements a trait for it fails (for a
///   `mock`, see `mock = path`).
/// - **A macro that drops the attributes of the item** drops the runner too. Then nothing
///   announces the item, so `#[announce]` also emits a *sentinel* that fails at the
///   definition if the runner never runs. For a struct, enum or union without generics,
///   `mock` or `emit_item = false`, the error is "`S` is not announced". For everything
///   else it is "cannot find macro `S`".
/// - **A macro that announces what it produces** must put the attribute first among the
///   attributes of its output: `quote! { #[announce::announce(..)] #item }`. Added below
///   the others, a qualified path such as `#[::announce::announce]` is an error, and a bare
///   `#[announce]` or a renamed import makes a second trampoline (E0252).
///
/// # Calling a trampoline
///
/// ```text
/// path::Item! { [path::Item!, other::Def!, cb!] REST }
/// // cb! { @announce_format "2" [cb!] other::Def! => [META] { DEF } path::Item! => [META] { ITEM } REST }
/// ```
///
/// The bracketed list names the trampolines to call, then the callback. Each trampoline
/// adds its entry and calls the next element. So `cb!` runs once, with every definition.
/// The newest entry comes first, and `REST` is never touched ([wire format]).
///
/// - A list element is `path!`, `#[derive(path)] Name` or `#[attr] Name`. The last two
///   reach a trampoline through a derive or attribute macro that owns the name (see
///   `macro_name`). They work in item position only. `Name` names the item that carries
///   the entry to the macro. Without it, the trampoline `Tr!` uses one name of its own,
///   so two derive steps of `Tr!` without a name in one module collide: "the name
///   `name_the_attribute_step_of_Tr_..` is defined multiple times". Give each a name. A
///   list that [`announce::format`] builds names its steps itself.
/// - A leading `(..)` group of global options is passed on unchanged.
/// - A *transformer* is a list element right after the definition. It rewrites the entry,
///   as in `[Item!, ::announce::signature_only!, cb!]`. See
///   [`signature_only!`](macro@signature_only), or write your own with
///   `announce::transform::transformer`. The caller chooses transformers, never the
///   definition.
/// - The call works in every position: item, statement, expression, type and pattern. A
///   long chain can reach `recursion_limit` (see [Size and recursion](#size-and-recursion)).
///
/// # Visibility of the trampoline
///
/// The trampoline has the visibility of the item. The trampoline of a `pub` item is exported
/// from the crate, and callers in other crates name it by the path of the item:
/// `path::to::Item!`.
///
/// In a proc-macro crate, the trampoline of a `pub` item is `pub(crate)`. Rustc does not let a
/// proc-macro crate export a `macro_rules!`. Such a crate exports only its `#[proc_macro*]`
/// functions, so an item with `pub` is in a private module, and its trampoline is of use in
/// that crate only.
///
/// # Checks and attributes of your own
///
/// A check can own attribute names. Then you can put attributes of your own inside the
/// item. Rustc would reject them, because no derive declares them:
///
/// ```ignore
/// #[announce(my_lib::check)]
/// pub struct S { #[my_lib(skip)] pub a: u8, pub b: u8 }
/// ```
///
/// - `#[announce]` **removes** the owned attributes from the item it emits, so rustc never
///   sees them.
/// - The item that callbacks receive **keeps** them. `META` lists the names as
///   `attrs(my_lib, other)`. A callback reads the names with `announce::format::Entry::owned_attrs`
///   and the attributes with `announce::format::Entry::owned_attributes`. A callback that emits
///   the item itself must remove them first: `announce::format::Entry::item_resolved` and
///   `item_without_owned_attrs` do.
/// - The check gets the item **with** them. It can validate them, and its `compile_error!`
///   points at the attribute. It gets the item as written here: before the `#[cfg]` and
///   `#[cfg_attr]` inside it are evaluated, before the attribute macros below `#[announce]`
///   expand, and with its docs. So it also sees a field that a `#[cfg]` removes, and an owned
///   attribute that a `#[cfg_attr]` on a field would give is not yet one. (rustc evaluates
///   the `#[cfg]` and `#[cfg_attr]` on the item itself before `#[announce]` expands.)
///
/// Put `#[announce]` above the owned attributes of the item itself. Rustc resolves
/// attributes from the top, so an attribute above `#[announce]` is rejected before
/// `#[announce]` can remove it.
///
/// A name that rustc or a standard tool uses (`cfg`, `doc`, `derive`, `allow`, `rustc_*`, ..)
/// cannot be owned. Two checks must not own the same name for different purposes. The
/// other macros on the item see the owned attributes, and must leave them alone.
///
/// With checks, `#[announce]` calls each check once, with the item, and the check answers which
/// attribute names it owns. **Every check must answer**, even one that owns none.
/// `announce::check::checker` answers and runs the check, for a proc-macro check. A
/// `macro_rules!` check does its work in its arm for the query, and does not get the arguments
/// of the check: write it with `checker` if it needs them. The exact rules and the protocol are
/// in [`announce::check`].
///
/// # Docs
///
/// Callbacks do not need docs. So **the item that callbacks receive has no doc
/// attributes**. The item that `#[announce]` emits keeps them, so rustdoc and
/// `#![deny(missing_docs)]` work as usual. Dropping docs makes the trampoline smaller. (A check
/// gets the item as written, so it sees them.)
///
/// - Removed: every `#[doc = ..]` attribute. This covers `///`, `//!` and
///   `#[doc = include_str!(..)]`. It works on fields, variants, methods and inline `mod`
///   too, but not inside macro invocations and `macro_rules!` bodies. Announce evaluates
///   `#[cfg]` and `#[cfg_attr]` first, so `#[cfg_attr(feature = "x", doc = "..")]` goes
///   too.
/// - Kept: the list forms, such as `#[doc(hidden)]` and `#[doc(alias = "x")]`.
/// - `docs = true` keeps all doc attributes.
///
/// # Size and recursion
///
/// The item and its `META` live in the trampoline's body, so they add to the metadata of
/// the defining crate. `layout` chooses how the trampoline holds the item. Callbacks see
/// the same tokens either way.
///
/// - `direct`: the item is copied into each of the three arms. A call is one macro
///   expansion, or two if the item or its `META` contains `$`: the first only adds a `$` for
///   the arms to bind. The derive and attribute route adds it, so it has no first expansion.
/// - `single`: the item is held once, so the metadata is about a third of `direct`.
///   A call takes three nested expansions, or two through the derive and attribute route.
/// - `auto` (the default): `single` for an item of more than 300 tokens with its `META`, else
///   `direct`.
///
/// Rustc's `recursion_limit` is 128 by default. It counts nested expansions, and a chain
/// nests all of its macros. A chain fits the default limit with up to 127 small
/// definitions, 63 small ones that contain `$`, or 42 large ones. A longer chain needs
/// `#![recursion_limit = "256"]`, or more, in the crate that makes the call.
///
/// # Type context
///
/// Callbacks use the item's tokens in another crate. So every path in them must mean the
/// same thing there. [type-leak](https://docs.rs/type-leak) does the analysis. Without a
/// `repeater`, every path must resolve everywhere, and `#[announce]` reports at the definition
/// each one that does not, in type-leak's words. With a `repeater`, the relative types are
/// carried, and the parts that no repeater can carry go to the callback, which decides. Most
/// items need nothing.
///
/// ## What resolves everywhere
///
/// announce gives type-leak these [`Rules`], which say what a callback may write as written:
///
/// - `crate::..`, `$crate::..` and absolute `::..` paths, such as `::std::vec::Vec<u8>`
///   ([`crate_paths`], [`external_crates`]).
/// - Primitive types, unless `allow_primitive = false` ([`primitive`]). They are copied as
///   written, so the module of the definition must not shadow them: a `struct u8;` there is
///   an error at the definition.
/// - The std prelude, only with `allow_std_prelude = true` ([`prelude`] has the names). It is
///   off by default, because the caller's prelude may differ. With the option, `TryFrom`,
///   `TryInto` and `FromIterator` are allowed too. They are in the 2021 prelude, which [`prelude`]
///   leaves out, so a copy in a crate of edition 2015 or 2018 cannot resolve them. Other names of
///   later preludes (`Future`, `IntoFuture`) are not allowed.
///
/// And two promises, for what type-leak cannot see in the syntax. A name alone in generic
/// arguments (`Item` in `T: ::core::convert::AsRef<Item>`) is a type, not a const
/// ([`bare_types`]): where type-leak cannot leak the type that holds it, it leaks the name, and
/// rustc checks it at the impl in the defining crate (E0573 for a const). And a path that a
/// callback writes as written hides no lifetime in the output of a signature where the host for
/// `Self` adds one ([`NoLifetimes`]): E0106 at the callback's copy if it does.
///
/// Any other type that depends on where it is written is *relative*, for example a `Local`
/// imported by a `use`. The docs of type-leak's [`Leaker`] say which types depend on it.
///
/// ## Relative types: `repeater`
///
/// An item with relative types needs a `repeater`, or its types written with absolute paths.
/// A *repeater* is a module of the defining crate that carries the types to the callback.
/// Create it with [`define_repeater!`], and name it as `crate::path::to::__repeater` in the
/// option. It works on a struct, enum, union and trait.
///
/// ```ignore
/// # fn main() {}
/// mod inner { pub struct Local(pub u8); }
/// use inner::Local;
///
/// announce::define_repeater!(crate::__repeater);
///
/// // `Local` and `Vec<T>` are relative here.
/// #[announce::announce(repeater = crate::__repeater)]
/// pub struct Holder<T> { pub a: Local, pub b: Vec<T>, pub c: u8 }
/// ```
///
/// For each relative type, `#[announce]` emits an impl of a trait of the repeater next to the
/// item: type-leak writes the impl, with `#[allow(non_local_definitions)]` for an item in a
/// function body, where the trait and `()` are not the body's. [`Referrer::repeater_impls`] says
/// which type it is for. With a `repeater`, `META` always has one more element, `type_leak(..)`,
/// with errors in it or without. Without a `repeater` it has none. A callback reads it with
/// `announce::format::Entry::type_leak`. Its format is in [`announce::format::TypeLeak`].
/// `Entry::item_resolved` is the item as a callback emits it: without the owned attributes, and
/// with each relative type rewritten to a plain trait projection of the repeater,
/// `<HOST as $crate::__repeater::Repeater9<(ARGS,), KEY>>::Type`, which type-leak writes
/// ([`DigitProjection`]). The definer writes that type of each entry into the `types` of
/// `type_leak(..)`, with `Self` for the host, and the copy writes its own `Self` there
/// ([`announce::format::TableProjection`]). The copy has no macro in a type: a built-in derive on
/// a generic copy works, a crate that copies its own items needs no `allow` for it, and a `syn`
/// visitor sees the generics of the item in the types. The docs of [`Projection::type_of`] say
/// what `HOST` is, and those of [`SelfRequirement`] say when a callback writes the definer's type
/// for `Self`. A callback that rewrites the copy reads the notes of `Entry::item_resolved`.
///
/// The impl is `pub`, so each relative type that the item names must be `pub` too. A private or
/// `pub(crate)` `Local` is rustc's error E0446 (private type in public interface), at the type in
/// the item. It is so also where the item itself is private. Make the type `pub`: a
/// `pub struct Local` in a private module is enough.
///
/// The repeater module is the one that [`DigitRepeater`] writes ([`Repeater::define`]). Its docs
/// say what the module holds and where it can be.
///
/// ## What a repeater does not carry
///
/// A repeater carries types only. type-leak finds the parts that no repeater can carry, such
/// as a relative trait path in a bound. Its [`Reason`] lists the causes, each with what to
/// write instead. With a `repeater`, `#[announce]` does not report them. They are in the
/// `referrer` of the `type_leak(..)` element, and the callback decides.
/// `Entry::item_resolved` visits the item, and then reports the errors that the copy writes, all
/// of them, as errors in type-leak's own words. A callback can accept some first, with
/// [`Referrer::assume`] on the `referrer` of the table, and end with [`Referrer::finish`] after
/// its visit. It must know that the part compiles as written where it copies it. The element is
/// there with no errors in it if there is nothing to report.
///
/// Without a `repeater` nothing is carried, and callbacks copy the item as written. So
/// `#[announce]` reports at the definition the errors that `Entry::item_resolved` would, with the
/// same words, at the same tokens (see [Errors at the definition](#errors-at-the-definition)).
/// One that only a type written for `Self` makes is not among them.
///
/// An item meant for its own module can have its consumers require the call to be there. The
/// callback visits the item with [`TypeLeak::resolve`]: the entries go through the repeater, and
/// the parts of the errors stay as written. It takes the errors that `resolve` returns, and puts
/// the check of [`Entry::same_context_check`] in front of the copy. In the module of the item the
/// check compiles, and those parts resolve. Anywhere else it is a compile error at each of them,
/// instead of the callback's. A definition with errors in its table has a private marker next to
/// it, for that. The docs of `Entry::same_context_check` say what counts as the module.
///
/// A const generic of a type that is not a primitive (`const N: Size`) is such an error too
/// ([`Reason::ConstWithoutSlot`]): the repeater carries a const by its primitive type only.
///
/// ## Errors at the definition
///
/// `#[announce]` reports these, all at once.
///
/// - Every error in the options, each starting with `announce:` (and naming the option when its
///   value is wrong). The item is announced with the options that could be read, so that the
///   trampoline exists and its uses compile: the errors of the options are the only ones. The old
///   `crate = path` is read as `announce = path`. Not so with an error in `mock`, `emit_item`,
///   `repeater` or `macro_name`, or a check or `meta` entry with a reserved name: the output is not known then,
///   and the result is the errors, with the item as written (not emitted with `mock` or
///   `emit_item = false`).
/// - Without a `repeater`, an item with relative types gets one error at each of them, once for
///   the same text. It starts with `announce:` and says why, and that the fix is an absolute path
///   or a `repeater` (and how to define it). A type alias takes no `repeater`: write
///   `::core::option::Option<crate::Local>`, not `Option<Local>`.
/// - Without a `repeater`, every error that type-leak finds in the item as written, in its own
///   words and at its own tokens. They are errors in an alias too.
/// - With a `repeater`, none of type-leak's: they are in the table. A `repeater` on a type alias
///   or on an inline module is an error.
/// - With a `repeater`, a relative type that is not `pub` is rustc's error E0446, not
///   announce's (see [Relative types](#relative-types-repeater)).
/// - With `mock` and a `repeater`, a relative type that names `Self` (`Wrap<Self>`,
///   `Wrap<Self::Item>`) gets one error, at the type: the mock is not emitted, and the impl of
///   that type is for the item, or writes its type. Write the type with an absolute path
///   (`crate::Wrap<Self>`, which is no entry). The types that need no `Self` are carried as for
///   any item.
///
/// ## What is not checked
///
/// - Bodies of provided trait methods. `fn g(&self) -> u8 { helper() }` passes, but a
///   callback that re-emits the body needs `helper` to resolve.
///   [`signature_only!`](macro@signature_only) replaces such bodies.
/// - Attributes, except for the value of `#[name = value]`. The arguments of `#[name(..)]`, such
///   as `#[serde(with = "m")]`, the path of an attribute, the paths in `#[derive(..)]` and the
///   arguments of `#[cfg_attr(..)]` are not read. The value of `#[name = value]` is read as an
///   expression, so a relative path in it (`#[name = Local]`) is an error of type-leak: at the
///   definition, or in the table with a `repeater`.
///
/// ## Inline modules
///
/// Inline modules are not analysed, and a `repeater` on one is an error. A library that
/// handles the paths itself announces a copy wrapped in an inline `mod` of the same name,
/// with `emit_item = false`:
///
/// ```
/// # use announce::announce;
/// #[announce(emit_item = false, macro_name = MyTraitCopy, meta = my_lib::info(..))]
/// pub mod MyTrait { pub trait MyTrait: Base { fn f(&self) -> Local; } }
/// ```
///
/// Only the trampoline is emitted, not the `mod`, so the copy does not clash with the real
/// `MyTrait`. The library makes every path in the module resolve for its callbacks, and a
/// callback unwraps the module. The copy is another item, so it has its own `macro_name`.
///
/// # The `Announce` impl
///
/// `#[announce]` also implements the `Announce` trait, so code that uses an item can ask
/// for a clear error when the item is not announced. The impl is for structs, enums and
/// unions, and for `dyn Trait` of simple dyn-compatible traits. Simple means no generics, only `&self` or
/// `&mut self` methods, and at most `Send` and `Sync` as supertraits. With
/// `emit_item = false` or `mock` there is no impl.
///
/// [`TypeLeak::resolve`]: format::TypeLeak::resolve
/// [`Entry::same_context_check`]: format::Entry::same_context_check
/// [wire format]: mod@format
/// [`announce::check`]: check
/// [`announce::format::TypeLeak`]: format::TypeLeak
/// [`announce::format::TableProjection`]: format::TableProjection
/// [`announce::format`]: mod@format
/// [`announce::machinery`]: machinery
/// [`Rules`]: type_leak::Rules
/// [`crate_paths`]: type_leak::Rules::crate_paths
/// [`external_crates`]: type_leak::Rules::external_crates
/// [`primitive`]: type_leak::Rules::primitive
/// [`prelude`]: type_leak::Rules::prelude
/// [`bare_types`]: type_leak::Rules::bare_types
/// [`NoLifetimes`]: type_leak::Assumption::NoLifetimes
/// [`Leaker`]: type_leak::Leaker
/// [`Reason`]: type_leak::Reason
/// [`Referrer::assume`]: type_leak::Referrer::assume
/// [`Referrer::finish`]: type_leak::Referrer::finish
/// [`Reason::ConstWithoutSlot`]: type_leak::Reason::ConstWithoutSlot
/// [`Referrer::repeater_impls`]: type_leak::Referrer::repeater_impls
/// [`Projection::type_of`]: type_leak::repeater::Projection::type_of
/// [`SelfRequirement`]: type_leak::SelfRequirement
/// [`DigitProjection`]: type_leak::repeater::DigitProjection
/// [`DigitRepeater`]: type_leak::repeater::DigitRepeater
/// [`Repeater::define`]: type_leak::repeater::Repeater::define
pub use announce_macros::announce;

/// Defines the repeater module that `#[announce(repeater = ..)]` needs.
///
/// ```ignore
/// # fn main() {}
/// # mod inner { pub struct Local(pub u8); }
/// # use inner::Local;
/// // In the defining crate, at a path that callers can reach (here the crate root).
/// announce::define_repeater!(crate::__repeater);
///
/// #[announce::announce(repeater = crate::__repeater)]
/// pub struct Holder { pub a: Local }
/// ```
///
/// The input is the path of the module in the crate that expands the macro: `crate::__repeater`,
/// or `crate::detail::__repeater` where the macro is in `pub mod detail`. A `$crate::..` path is
/// accepted too, for a `macro_rules!` that calls this macro. The old form `define_repeater!(pub
/// Repeater)`, which defined a trait, is an error. The output is the module that
/// [`Repeater::define()`] of a [`DigitRepeater`] with 17 traits returns, always `pub`: its docs say
/// what it holds, where it can be, and what it needs from the crate. Do not write or implement its
/// items: `#[announce]` writes the impls, and the copies in other crates name its traits through
/// the types that it writes into the `type_leak(..)` META (`types`, in
/// [`announce::format::TypeLeak`]).
///
/// The path must be the module where the macro is called. A wrong path would fail in a callback
/// in another crate, far from the cause, so the module has a check where it is called: a path to
/// nothing is an error at the path (E0433), and the path of another repeater module is a mismatch
/// of types (E0308). type-leak writes the check, a hidden `const _` inside the module. A path
/// that cannot name a module of the crate is its error at the path.
///
/// This macro cannot be used in a proc-macro crate: rustc lets such a crate export only its proc
/// macros, and the module is `pub`. A repeater is of no use there.
///
/// The crate that expands this macro needs the 2018 edition or later, and Rust 1.59: the traits
/// of the module have defaults for const parameters (the docs of [`Repeater::define()`]). A crate
/// that only uses a repeater of another crate does not expand it.
///
/// See [Type context](macro@crate::announce#type-context) for what a `repeater` does.
///
/// [`Repeater::define()`]: crate::type_leak::repeater::Repeater::define
/// [`DigitRepeater`]: crate::type_leak::repeater::DigitRepeater
/// [`announce::format::TypeLeak`]: crate::format::TypeLeak
pub use announce_macros::define_repeater;

/// Transformer that strips the newest entry's item down to signatures.
///
/// Put it in the list right after the definition. The callback then gets the
/// definition with the function bodies replaced, not the code itself.
///
/// ```text
/// Item! { [Item!, ::announce::signature_only!, cb!] REST }
/// ```
///
/// For a trait `Greet` and a module `util`, the callback gets the second form
/// instead of the first:
///
/// ```text
/// // before
/// pub trait Greet {
///     fn name(&self) -> u32;
///     fn hi(&self) -> u32 { 42 }
/// }
/// pub mod util {
///     pub fn plain() -> u32 { 7 }
///     pub const fn zero() -> u32 { 0 }
///     pub fn evens() -> impl Iterator<Item = u32> { (0..4).step_by(2) }
/// }
///
/// // after
/// pub trait Greet {
///     fn name(&self) -> u32;
///     fn hi(&self) -> u32 { ::core::unimplemented!() }
/// }
/// pub mod util {
///     pub fn plain() -> u32 { ::core::unimplemented!() }
///     pub const fn zero() -> u32 { 0 }                                   // kept: const fn
///     pub fn evens() -> impl Iterator<Item = u32> { (0..4).step_by(2) } // kept: impl Trait
/// }
/// ```
///
/// The rules:
///
/// - Provided trait methods, fns in modules (also nested ones) and methods in impl
///   blocks get the body `{ ::core::unimplemented!() }`.
/// - Required trait methods stay as they are, so a callback can still tell them from
///   provided ones.
/// - The body of a `const fn` and of a fn that returns `impl Trait` is kept, because a
///   placeholder would not compile there if the callback emits the item.
/// - Structs, enums, unions and type aliases are unchanged.
///
/// To write your own transformer, use [`announce::transform::transformer`]. The function
/// [`announce::transform::signature_only`] does this rewrite on a `syn::Item`.
///
/// [`announce::transform::transformer`]: fn@transform::transformer
/// [`announce::transform::signature_only`]: fn@transform::signature_only
pub use announce_macros::signature_only;

/// Marks an announced item.
///
/// `#[announce]` implements it for structs, enums and unions, and for `dyn Trait`
/// of simple dyn-compatible traits. See
/// [The `Announce` impl](macro@crate::announce#the-announce-impl).
///
/// A consumer can require `T: Announce` next to a trampoline call. That gives a
/// clear error when the callee was not announced.
#[cfg_attr(
    announce_diagnostic,
    diagnostic::on_unimplemented(
        message = "`{Self}` is not announced: its definition has no `#[announce]`",
        label = "not announced, so it has no trampoline to call",
        note = "add `#[announce]` to the definition of `{Self}`; for items of std and core, use the stand-ins of the `announce-std` crate"
    )
)]
pub trait Announce {}

/// Re-export of [`type-leak`](https://docs.rs/type-leak), the library that the
/// `repeater` option and [`format::TypeLeak`] are built on.
///
/// It is the version that `announce-macros` and `announce::format` use. A macro
/// crate that works with the types announce leaks (for example through
/// [`format::TypeLeak`]) can name it through `announce`, and so
/// cannot end up with a second, incompatible copy.
///
/// Needs the feature `proc-macro-api`, which is on by default.
///
/// ```
/// let _leaker = announce::type_leak::Leaker::new();
/// ```
#[cfg(feature = "proc-macro-api")]
#[cfg_attr(docsrs, doc(cfg(feature = "proc-macro-api")))]
pub use type_leak;

#[cfg(feature = "proc-macro-api")]
#[cfg_attr(docsrs, doc(cfg(feature = "proc-macro-api")))]
#[doc(inline)]
pub use announce_core::{check, format, transform};

#[cfg(feature = "proc-macro-api")]
#[cfg_attr(docsrs, doc(cfg(feature = "proc-macro-api")))]
pub mod machinery;

/// The attributes of an item are replaced by new ones, and the item is kept as it is: what the
/// runner of `#[announce]` emits where a fragment of a `macro_rules!` is in the item. Not part of
/// the API, never written by hand.
///
/// `#[announce]` puts its runner among the attributes of the item, so it takes the attributes
/// out of the item and puts new ones in. A proc macro that reads the tokens of an item and emits
/// them again turns a group without delimiters that a fragment made (`$t:ty` with
/// `dyn A + B`: `&'static $t`) into one that the parser skips, and `&'static dyn A + B` is an
/// error. A `macro_rules!` that gets the item as `tt`s and emits them again keeps the group, so
/// the runner emits `__announce_splice! { [NEW ATTRIBUTES] ITEM }`: the first rules drop the
/// attributes of the item (`#` and a bracketed group), eight at a time and then one at a time
/// (an item can have many: a `///` is one each, and a call that makes one more level of
/// expansion for each would reach the recursion limit), and the last one puts the new ones in
/// front of the rest. The path to itself is `$crate::`, so it needs no name in scope and no
/// prelude.
#[doc(hidden)]
#[macro_export]
macro_rules! __announce_splice {
    (
        [$($new:tt)*]
        # [$($o1:tt)*] # [$($o2:tt)*] # [$($o3:tt)*] # [$($o4:tt)*]
        # [$($o5:tt)*] # [$($o6:tt)*] # [$($o7:tt)*] # [$($o8:tt)*]
        $($rest:tt)*
    ) => {
        $crate::__announce_splice! { [$($new)*] $($rest)* }
    };
    ([$($new:tt)*] # [$($old:tt)*] $($rest:tt)*) => {
        $crate::__announce_splice! { [$($new)*] $($rest)* }
    };
    ([$($new:tt)*] $($rest:tt)*) => {
        $($new)* $($rest)*
    };
}

#[doc(hidden)]
pub mod __private {
    pub use crate::__announce_splice;
    pub use announce_macros::{__announce_runner, finish, remove, Capture};
}
