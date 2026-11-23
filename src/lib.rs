#![doc = include_str!("../README.md")]
#![doc(html_logo_url = "https://raw.githubusercontent.com/yasuo-ozu/announce/main/logo.png")]
#![doc(html_favicon_url = "https://raw.githubusercontent.com/yasuo-ozu/announce/main/logo.png")]
#![no_std]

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
///     @announce_format "1"
///     [my_callback!]
///     path::to::Greet! => [META] { pub trait Greet { fn hi(&self) -> &'static str; } }
///     REST
/// }
/// ```
///
/// `@announce_format "1"` is the version of the [wire format]. Announce starts every call it
/// makes with it. A call by hand needs none.
///
/// `META` lists what the definer attached, such as checks and `meta` entries. In the item,
/// `#[cfg]` is already evaluated in the defining crate, `crate::` reads `$crate::`, and doc
/// attributes are gone (see [Docs](#docs)).
///
/// Write callbacks with [`announce::format`]. To announce items that your own proc macro
/// builds, use [`announce::machinery`].
///
/// # Options
///
/// Options go in the attribute, separated by commas:
/// `#[announce(macro_name = Name, my_lib::check)]`.
///
/// - `macro_name = Ident`: the name of the trampoline. Default: the item's name. Set it
///   when a derive or attribute macro owns that name. The derive can then call the
///   trampoline with `announce::format::redirect`.
/// - `crate = path`: the path to the `announce` crate in generated code. Default: read
///   from the `Cargo.toml` of the crate being compiled, so a renamed dependency works.
///   A proc-macro library whose users do not depend on `announce` must set it.
/// - `meta = path(args)`: adds `path(args)` to `META`. It is never called. You can repeat
///   it.
/// - `path` or `path(args)`, without `=`: a check. It runs at the definition, as
///   `path! { @announce_format "1" (args), ITEM }`, with `()` for a bare `path`. So its
///   `compile_error!` shows where the item is defined, not where it is used. A check is
///   also listed in `META`. See
///   [Checks and attributes of your own](#checks-and-attributes-of-your-own).
/// - `mock = path`: the item stands in for the item at `path`. `announce-std` uses this
///   for std items. The item is kept in a hidden module, so it is still type-checked.
///   `META` gets `mock(path)`.
/// - `repeater = crate::__repeater`: lets the item use types that do not resolve in other
///   crates. It names a module that [`define_repeater!`] defines. See
///   [Type context](#type-context).
/// - `allow_primitive = bool`: primitive types need no repeater
///   ([`Rules::primitive`](type_leak::Rules::primitive)). Default: `true`. The type of a
///   const parameter (`const N: u8`) is copied as written either way.
/// - `allow_std_prelude = bool`: bare names of the std prelude need no repeater
///   ([`Rules::prelude`](type_leak::Rules::prelude)). Default: `false`.
/// - `emit_item = bool`: with `false`, emit only the trampoline, not the item.
///   Default: `true`. See [Inline modules](#inline-modules).
/// - `layout = auto | single | direct` (advanced): how the trampoline holds the item.
///   Default: `auto`. See [Size and recursion](#size-and-recursion).
/// - `docs = bool`: with `true`, the item that callbacks and checks receive keeps its doc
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
/// - **Merging.** Announce adds up the checks and `meta` entries, without duplicates.
///   `allow_primitive`, `allow_std_prelude` and `docs` are on if any announcement turns
///   them on. `emit_item` is off if any announcement turns it off. `crate` is the first
///   announcement's, else the other's. `mock`, `repeater` and `layout` take the value that
///   is set. Two different values are an error. So are two different names of the
///   trampoline: one item has one trampoline.
/// - **`crate = ..`** goes on the first announcement, the topmost `#[announce]`, because it
///   writes the runner. A crate that reaches `announce` only through a re-export needs it
///   there, or on every announcement. On a later one alone, the path does not resolve
///   (E0433).
/// - **`mock` and `emit_item = false`** drop the item at the end, after the macros below
///   `#[announce]` have expanded on it. A derive that implements a trait for it fails.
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
/// // cb! { @announce_format "1" [cb!] other::Def! => [META] { DEF } path::Item! => [META] { ITEM } REST }
/// ```
///
/// The bracketed list names the trampolines to call, then the callback. Each trampoline
/// adds its entry and calls the next element. So `cb!` runs once, with every definition.
/// The newest entry comes first, and `REST` is never touched ([wire format]).
///
/// - A list element is `path!`, `#[derive(path)] Name` or `#[attr] Name`. The last two
///   reach a trampoline through a derive or attribute macro that owns the name (see
///   `macro_name`). They work in item position only.
/// - A leading `(..)` group of global options is passed on unchanged.
/// - A *transformer* is a list element right after the definition. It rewrites the entry,
///   as in `[Item!, ::announce::signature_only!, cb!]`. See
///   [`signature_only!`](macro@signature_only), or write your own with
///   `announce::transform::transformer`. The caller chooses transformers, never the
///   definition.
/// - The call works in every position: item, statement, expression, type and pattern. A
///   long chain can reach `recursion_limit` (see [Size and recursion](#size-and-recursion)).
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
///   `attrs(my_lib, other)`. A callback that emits the item itself must remove them
///   first, with `announce::format::Entry::item_without_owned_attrs`.
/// - The check gets the item **with** them. It can validate them, and its `compile_error!`
///   points at the attribute.
///
/// Put `#[announce]` above the owned attributes of the item itself. Rustc resolves
/// attributes from the top, so an attribute above `#[announce]` is rejected before
/// `#[announce]` can remove it.
///
/// A name that rustc or a standard tool uses (`cfg`, `doc`, `derive`, `allow`, `rustc_*`, ..)
/// cannot be owned. Two checks must not own the same name for different purposes. The
/// other macros on the item see the owned attributes, and must leave them alone.
///
/// With checks, `#[announce]` first asks each check which attribute names it owns.
/// **Every check must answer**, even one that owns none. `announce::check::check` answers
/// for a proc-macro check. A `macro_rules!` check needs one more arm. The exact rules and
/// the protocol are in [`announce::check`].
///
/// # Docs
///
/// Callbacks do not need docs. So **the item that callbacks and checks receive has no doc
/// attributes**. The item that `#[announce]` emits keeps them, so rustdoc and
/// `#![deny(missing_docs)]` work as usual. Dropping docs makes the trampoline smaller.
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
///   expansion.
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
/// same thing there. [type-leak](type_leak) does the analysis. Without a `repeater`, every
/// path must resolve everywhere, and `#[announce]` reports at the definition each one that
/// does not, in type-leak's words. With a `repeater`, the relative types are carried, and the
/// parts that no repeater can carry go to the callback, which decides. Most items need
/// nothing.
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
///   off by default, because the caller's prelude may differ.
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
/// item. It is for `()`. For a type that names `Self`, it depends on the item. For a `pub`
/// struct, enum or union, the impl is for `()` too, and writes the item's type for `Self`. For
/// another struct, enum or union, it is for the item itself. For a trait, it is for any
/// implementor of the trait. With a `repeater`, `META` always has one
/// more element, `type_leak(..)`, with errors in it or without. Without a `repeater` it has none. A
/// callback reads it with `announce::format::Entry::type_leak`. Its format is in
/// [`announce::format::TypeLeak`]. `Entry::item_resolved` rewrites each relative type in the
/// item to a call of the macro of the repeater, `$crate::__repeater_proj!(..)`. The macro expands
/// to `<HOST as $crate::__repeater::RepeaterN<ARGS, KEY>>::Type`. That resolves in any crate,
/// because `$crate` is the defining crate. `HOST` is `()` where the impl is for `()`, else `Self`.
/// With `HOST` = `Self`, the type resolves where `Self` is the type of the impl. A copy in another
/// crate is another type, so there the callback writes the definer's type for `Self` (type-leak's
/// `Visitor::with_self`). A `pub` struct, enum or union needs it only for a bound that names
/// `Self` (`T: AsRef<Self>`).
///
/// The repeater module has a macro, `NAME_proj!`, where `NAME` is the name of the module.
/// `#[macro_export]` puts the macro at the root of the crate, whatever the path of the module. So
/// two repeaters in one crate need two different names: `__repeater` and `__other_repeater`, not
/// `a::__repeater` and `b::__repeater`.
///
/// A crate that defines a repeater and also calls the trampolines of its own items (a callback in
/// the same crate) needs this at its root:
/// `#![allow(macro_expanded_macro_exports_accessed_by_absolute_paths)]`. The macro of the repeater
/// is written by a proc macro, and the copies call it by an absolute path. rustc denies that
/// lint by default, and an `#[allow]` on an item does not work.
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
/// Without a `repeater` nothing is carried, so `#[announce]` reports every one of them at the
/// definition, with the same words, at the same tokens (see
/// [Errors at the definition](#errors-at-the-definition)).
///
/// An item meant for its own module can let its consumers accept them there: a caller puts
/// [`announce::same_context!`] in the chain in front of the callback. In the module of the item
/// it forwards the item with the errors accepted, so the callback copies those parts as written.
/// Anywhere else it is a compile error at each of them, instead of the callback's. A definition
/// with errors in its table has a private marker next to it, which only its module can see, for
/// that.
///
/// A const generic of a type that is not a primitive (`const N: Size`) is such an error too
/// ([`Reason::ConstWithoutSlot`]): the repeater carries a const by its primitive type only.
///
/// ## Errors at the definition
///
/// `#[announce]` reports these, all at once.
///
/// - Without a `repeater`, an item with relative types gets one error, at its name, that lists
///   them. Add the option, or write the paths absolutely. A type alias takes no `repeater`:
///   write `::core::option::Option<crate::Local>`, not `Option<Local>`.
/// - Without a `repeater`, every error that type-leak finds, in its own words and at its own
///   tokens. They are errors in an alias too.
/// - With a `repeater`, none of type-leak's: they are in the table. A `repeater` on a type alias
///   or on an inline module is an error.
///
/// ## What is not checked
///
/// - Bodies of provided trait methods. `fn g(&self) -> u8 { helper() }` passes, but a
///   callback that re-emits the body needs `helper` to resolve.
///   [`signature_only!`](macro@signature_only) replaces such bodies.
/// - Attribute arguments, such as `#[serde(with = "m")]`.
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
/// [`announce::same_context!`]: macro@crate::same_context
/// [wire format]: mod@format
/// [`announce::check`]: check
/// [`announce::format::TypeLeak`]: format::TypeLeak
/// [`announce::format`]: mod@format
/// [`announce::machinery`]: machinery
/// [`Rules`]: type_leak::Rules
/// [`crate_paths`]: type_leak::Rules::crate_paths
/// [`external_crates`]: type_leak::Rules::external_crates
/// [`primitive`]: type_leak::Rules::primitive
/// [`prelude`]: type_leak::Rules::prelude
/// [`Leaker`]: type_leak::Leaker
/// [`Reason`]: type_leak::Reason
/// [`Referrer::assume`]: type_leak::Referrer::assume
/// [`Referrer::finish`]: type_leak::Referrer::finish
/// [`Reason::ConstWithoutSlot`]: type_leak::Reason::ConstWithoutSlot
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
/// [`type_leak::repeater_definition()`] returns, always `pub`: 17 traits and the macro
/// `NAME_proj!` (`NAME` is the name of the module, `__repeater_proj!` here). Do not write or
/// implement them: `#[announce]` writes the impls, and callbacks in other crates call the macro.
///
/// The module must be:
///
/// - reachable from the crate root, so that callers name it as `$crate::path::to::__repeater`
///   (each module on the way is `pub`);
/// - a module of the defining crate, because announce implements its traits for `()` or for a type
///   parameter, which the orphan rule only allows for a local trait.
///
/// `#[macro_export]` puts the macro `NAME_proj!` at the root of the crate, whatever the path of
/// the module. So two repeaters of one crate need two different names. A crate that expands this
/// macro and also calls the trampolines of its own items needs
/// `#![allow(macro_expanded_macro_exports_accessed_by_absolute_paths)]` at its root: an `#[allow]`
/// on an item does not work.
///
/// The crate that expands this macro needs Rust 1.59 (const parameters with
/// defaults) and the 2018 edition or later. `announce` itself needs 1.57, and so does
/// a crate that only uses a repeater of another crate.
///
/// See [Type context](macro@crate::announce#type-context) for what a `repeater` does.
///
/// [`type_leak::repeater_definition()`]: crate::type_leak::repeater_definition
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
/// of simple dyn-compatible traits (see
/// [The `Announce` impl](macro@crate::announce#the-announce-impl)). There is no
/// impl with `emit_item = false` or `mock`.
///
/// A consumer can require `T: Announce` next to a trampoline call. That gives a
/// clear error when the callee was not announced.
/// [`check::check_type`] and [`check::check_trait`] write that bound.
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
pub use type_leak;

// The docs of the modules are those of `announce_core::check`, `announce_core::format` and
// `announce_core::transform`, inlined here.
#[cfg(feature = "proc-macro-api")]
#[doc(inline)]
pub use announce_core::{check, format, transform};

#[cfg(feature = "proc-macro-api")]
pub mod machinery;

#[doc(hidden)]
pub mod __private {
    pub use announce_macros::{__announce_runner, finish, remove, same_context_impl, Capture};

    // The parts of the check of `same_context!`. It calls `__announce_ctx` on a `Probe<R>`: inside
    // the item's module the definition's private trait answers `ThisCallInTheModule`; elsewhere
    // only `ContextFallback` is found, after an autoref, and answers `ThisCall`.
    pub struct Probe<const R: u64>;
    pub struct ThisCallInTheModule;
    pub struct ThisCall;

    pub trait ContextFallback {
        fn __announce_ctx(self) -> ThisCall;
    }

    impl<const R: u64> ContextFallback for &Probe<R> {
        fn __announce_ctx(self) -> ThisCall {
            ThisCall
        }
    }
}

/// A callback for the chain of a trampoline call: it requires the call to be in the module of an
/// item that has parts which resolve there only, and lets the next callback copy those parts.
///
/// An item announced with a `repeater` can have parts that no repeater can carry, such as a
/// relative trait path in a bound (see
/// [What a repeater does not carry](macro@crate::announce#what-a-repeater-does-not-carry)). They
/// are in the item's table as errors of type-leak, and a callback copies them as written. There
/// they resolve only in the module of the item: the module itself, its function bodies and the
/// submodules that `use super::*`. `Entry::item_resolved` reports them as errors; a callback that
/// takes them decides that the call is in the right module. `same_context!` makes that decision
/// for it: put it in the chain, in front of the callback. For each item whose table has errors
/// it
///
/// - emits a check that fails to compile unless the call is in the module of the item. It gives
///   one error for each distinct error, at its tokens in the definition (all of them underlined)
///   and in type-leak's words, and
/// - forwards the item with its errors accepted
///   ([`Referrer::assume`](type_leak::Referrer::assume)), so the next callback's
///   `Entry::item_resolved` copies those parts as written. The same call removes the entries that
///   need no `Self` from the table: in the module of the item, the copy writes them as the item
///   does.
///
/// An item without a table, or whose table has no errors, passes through unchanged, as does
/// everything else the call carries. The next element is called as usual.
///
/// ```ignore
/// # fn main() {}
/// announce::define_repeater!(crate::__repeater);
///
/// mod m {
///     pub trait Base {}
///
///     // `Base` is a relative trait path: an error of type-leak in the table of `Item`.
///     #[announce::announce(repeater = crate::__repeater)]
///     pub struct Item<T: Base>(pub T);
///
///     // In the module of `Item`: it compiles, and `my_lib::callback!` gets `Item` with `Base`
///     // as written.
///     Item! { [Item!, announce::same_context!, my_lib::callback!] }
/// }
///
/// // Outside the module: an error at `Base` in the definition.
/// m::Item! { [m::Item!, announce::same_context!, my_lib::callback!] }
/// ```
///
/// ```text
/// error[E0277]: use absolute path: 'Base'
///   --> src/main.rs:8:24
///    |
///  8 |     pub struct Item<T: Base>(pub T);
///    |                        ^^^^ relative path, not in scope where `m::Item!` is called
///    |
///    = help: the trait `InModuleOf_Item` is not implemented for `announce::__private::ThisCall`
///    = note: `m::Item` is used outside its module `m`
///    = note: write `Base` with an absolute path (e.g. `::my_crate::Base`)
/// note: required by a bound in `announce_check::Check::used_outside_its_module`
///   --> src/main.rs:16:4
///    |
/// 16 | m::Item! { [m::Item!, announce::same_context!, my_lib::callback!] }
///    |    ^^^^ required by this bound in `Check::used_outside_its_module`
/// ```
///
/// What decides is the module where the call expands, not how the name of the trampoline got
/// there. For a call in the body of a `macro_rules!` macro that is the module of the invocation,
/// not the module that defines the macro. A module that imports `Item` with `use` is outside,
/// even when `Base` is in scope in it.
///
/// The texts need Rust 1.78 (`#[diagnostic::on_unimplemented]`); 1.85 shortens the error. On
/// 1.78 and later the check does not compile in a `#[no_implicit_prelude]` module, which has no
/// `diagnostic` attributes in scope, so leave `same_context!` out of calls there.
///
/// The check is a `const _` item, so `same_context!` works in item and statement position, and in
/// expression position when the call starts with the `(expr)` option
/// (`Item! { (expr) [Item!, announce::same_context!, cb!] }`): the checks go in a block with the
/// value. It does not work in type or pattern position, where other trampoline calls do. It
/// never goes inside an `impl` or a `trait` block either: put it at module level beside the
/// impl (its answer depends only on the module where the call expands), and call the callback in
/// the impl without it:
///
/// ```text
/// Item! { [Item!, announce::same_context!] }        // module level: the check
/// impl S { Item! { [Item!, my::method_callback!] } }  // the real call, no check
/// ```
///
/// `same_context!` sees the items that have arrived at its place in the chain, not ones that a
/// later callback fetches (`Input::gather`), so list the trampolines in front of it.
#[macro_export]
macro_rules! same_context {
    ($($input:tt)*) => {
        $crate::__private::same_context_impl! { $crate, $($input)* }
    };
}
