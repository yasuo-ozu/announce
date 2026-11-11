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
/// Write callbacks with [`announce::helper`]. To announce items that your own proc macro
/// builds, use [`announce::machinery`].
///
/// # Options
///
/// Options go in the attribute, separated by commas:
/// `#[announce(macro_name = Name, my_lib::check)]`.
///
/// - `macro_name = Ident`: the name of the trampoline. Default: the item's name. Set it
///   when a derive or attribute macro owns that name. The derive can then call the
///   trampoline with `announce::helper::redirect`.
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
/// - `repeater = crate::Repeater`: lets the item use types that do not resolve in other
///   crates. See [Type context](#type-context).
/// - `allow_primitive = bool`: primitive types (`u8`, `bool`, `str`, ..) need no
///   repeater. Default: `true`.
/// - `allow_std_prelude = bool`: bare std prelude names (`String`, `Vec<u8>`,
///   `Option<T>`, `Clone`, ..) need no repeater. Default: `false`.
/// - `emit_item = bool`: with `false`, emit only the trampoline, not the item.
///   Default: `true`. See [Inline modules](#inline-modules).
/// - `layout = auto | single | direct` (advanced): how the trampoline holds the item.
///   Default: `auto`. See [Size and recursion](#size-and-recursion).
/// - `docs = bool`: with `true`, the item that callbacks and checks receive keeps its doc
///   attributes. Default: `false`. See [Docs](#docs).
/// - `strict = bool`: with `false`, a type or path that cannot be named outside its module
///   is recorded for the calls to check. It is not an error at the definition.
///   Default: `true`. See
///   [Items that resolve in their module only](#items-that-resolve-in-their-module-only).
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
///   them on. `strict` is off if any announcement says `strict = false`. `crate` is the
///   first announcement's, else the other's. `mock`, `repeater`, `layout` and `emit_item`
///   take the value that is set. Two different values are an error. So are two different
///   names of the trampoline: one item has one trampoline.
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
///   `announce::helper::transformer`. The caller chooses transformers, never the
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
///   first, with `announce::helper::Entry::item_without_owned_attrs`.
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
/// **Every check must answer**, even one that owns none. `announce::helper::check` answers
/// for a proc-macro check. A `macro_rules!` check needs one more arm. The exact rules and
/// the protocol are in [`announce::helper::attrs`].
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
/// - `auto` (the default): `single` for an item of more than 300 tokens with its `META`
///   (`announce::machinery::SINGLE_COPY_THRESHOLD`), else `direct`.
///
/// Rustc's `recursion_limit` is 128 by default. It counts nested expansions, and a chain
/// nests all of its macros. A chain fits the default limit with up to 127 small
/// definitions, 63 small ones that contain `$`, or 42 large ones. A longer chain needs
/// `#![recursion_limit = "256"]`, or more, in the crate that makes the call.
///
/// # Type context
///
/// Callbacks use the item's tokens in another crate. So every path in them must mean the
/// same thing there. `#[announce]` checks this at the definition and reports an error at a
/// path that would not resolve. Most items need nothing.
///
/// ## What resolves everywhere
///
/// - Primitive types (`u8`, `bool`, `str`, ..), unless `allow_primitive = false`. They are
///   copied as written, so the module of the definition must not shadow them: a
///   `struct u8;` there is an error at the definition.
/// - `crate::..`, `$crate::..` and absolute `::..` paths, such as `::std::vec::Vec<u8>`.
/// - The generic parameters of the item, its methods and its generic associated types.
/// - `Self`, and associated types such as `Self::Out` and `T::Output`.
/// - Std prelude names (`String`, `Vec<u8>`, `Option<T>`, `Clone`, ..), only with
///   `allow_std_prelude = true`. It is off by default, because the caller's prelude may
///   differ.
///
/// A type built only from these is fine too, such as `(u8, bool)` or `&'static str`.
/// Everything else is *relative*: a `Local` imported by a `use`, `super::X`, and
/// `std::vec::Vec<u8>` without the leading `::`. A bare `Vec<u8>` is relative unless
/// `allow_std_prelude = true`.
///
/// ## Relative types: `repeater`
///
/// A relative type is an error ("`Local` cannot be named outside its module") unless you
/// give a `repeater`. A *repeater* is a trait of the defining crate that carries the types
/// to the callback. Create it with [`define_repeater!`], and name it as
/// `crate::path::to::Repeater` in the option. It works on a struct, enum, union and trait.
///
/// ```ignore
/// # fn main() {}
/// mod inner { pub struct Local(pub u8); }
/// use inner::Local;
///
/// announce::define_repeater!(pub Repeater);
///
/// // `Local` and `Vec<T>` are relative here.
/// #[announce::announce(repeater = crate::Repeater)]
/// pub struct Holder<T> { pub a: Local, pub b: Vec<T>, pub c: u8 }
/// ```
///
/// For each relative type, `#[announce]` emits an impl of the repeater for `()` next to
/// the item. With a `repeater`, `META` always has one more element, `type_leak(..)`. A
/// callback reads it with `announce::helper::Entry::type_leak`. Its format is in
/// [`announce::helper::TypeLeak`]. `Entry::item_resolved` rewrites each relative type in the
/// item to `<() as $crate::Repeater<ARGS, KEY>>::Type`. That resolves in any crate, because
/// `$crate` is the defining crate.
///
/// ## What a repeater does not carry
///
/// A repeater carries types only. type-leak finds the parts that no repeater can carry, and
/// copies them as written. `#[announce]` does not report them. They are in the `result` of
/// the `type_leak(..)` element, and the callback decides. `Entry::item_resolved` reports
/// all of them as errors, in type-leak's own words. A callback can allow some first, with
/// `allow`, `ignore` or `ignore_if` of type-leak's `LeakerResult`. It must know that the
/// part compiles as written where it copies it. An item with such errors but no relative
/// type has the `type_leak(..)` element too, without `repeater` and `id`.
///
/// The common causes are:
///
/// - A relative trait path in a supertrait, a bound or a `where` clause. Write
///   `crate::Base` or `::core::fmt::Display`. `Sized` and `?Sized` may be bare. With
///   `allow_std_prelude = true`, so may the other prelude traits (`Clone`, `Send`, ..).
/// - A relative value path in an enum discriminant, a const default or a const argument of
///   a bound. Write `crate::N`.
/// - `Self` in a type alias, `Local<'_>`, a macro call in an array length (`[u8; two!()]`),
///   a relative type as the type of a const parameter, and a method lifetime that only a
///   relative type keeps (E0195).
///
/// type-leak lists all of them in its
/// [`Reason`](https://docs.rs/type-leak/latest/type_leak/enum.Reason.html), each with what
/// to write instead. A relative type that you write with an absolute path (`crate::..`,
/// `::other_crate::..`) needs no carrying.
///
/// ## Errors at the definition
///
/// `#[announce]` itself reports these. Each one points at its tokens in the item, and all
/// are reported at once.
///
/// - A relative type without a `repeater`. Add the option, or write the path absolutely.
/// - A relative type in a type alias, which takes no `repeater`. Write
///   `::core::option::Option<crate::Local>`, not `Option<Local>`.
/// - A relative type that names `Self`, as `Local<Self>` does. The impls of the repeater
///   are for `()`, which has no `Self`. `::std::boxed::Box<Self::Out>` and a bare
///   `Self::Out` are fine.
/// - A relative type that mentions a const parameter of a non-primitive type. The
///   parameter needs the type of a repeater's slot (`bool`, `char`, any integer).
///
/// ## Items that resolve in their module only
///
/// An item meant for its own module only is announced with `strict = false`. Then a
/// relative type without a `repeater`, or a type that cannot be carried, is no error at the
/// definition. Instead, `META` has a record, `type_leak_error(..)` ([wire format]), in place
/// of `type_leak(..)`. The item also gets a private marker. Only the module of the item can
/// see it: its function bodies and the submodules that `use super::*`. The caller or the
/// callback decides what the record means:
///
/// - `Entry::type_leak()` returns it as an error, with one line for each cause.
///   `Entry::leak_failure()` returns the record itself.
/// - `Entry::item_resolved(krate)` gives the item to emit and a check. With a record, the
///   item is as written, and the check (`LeakFailure::assume_success`) fails to compile
///   unless the call is in the item's module.
/// - [`announce::same_context!`] in the chain emits only that check. It works in item,
///   statement and `(expr)` position, not in type or pattern position. It does not report
///   the errors of type-leak.
///
/// A call is in the module where it expands, also for a call in the body of a
/// `macro_rules!` macro. A module that imports the trampoline with `use` is outside.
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
/// [wire format]: helper::Input#the-wire-format
/// [`announce::helper::attrs`]: helper::attrs
/// [`announce::helper::TypeLeak`]: helper::TypeLeak
/// [`announce::helper`]: helper
/// [`announce::machinery`]: machinery
pub use announce_macros::announce;

/// Defines the repeater trait that `#[announce(repeater = ..)]` needs.
///
/// ```ignore
/// # fn main() {}
/// # mod inner { pub struct Local(pub u8); }
/// # use inner::Local;
/// // In the defining crate, at a path that callers can reach (here the crate root).
/// announce::define_repeater!(pub Repeater);
///
/// #[announce::announce(repeater = crate::Repeater)]
/// pub struct Holder { pub a: Local }
/// ```
///
/// The input is a visibility and a name (`pub Repeater`, `pub(crate) Rep`, `Rep`).
/// The output is the trait that [`type_leak::repeater_definition()`] returns: a trait
/// with a type parameter for the generics, one `u128` const parameter, `KEY` (the id of the
/// announcement in its high half and the number of the entry in its low half,
/// [`type_leak::Projection::key`]), defaulted const parameters for the const generics of the
/// other primitive types, and the associated type `Type`. Do not write or implement it:
/// `#[announce]` writes the impls, and callbacks in other crates write the paths through it.
///
/// The trait must be:
///
/// - `pub` and reachable from the crate root, so that callers name it as
///   `$crate::path::to::Repeater`;
/// - a trait of the defining crate, because announce implements it for `()`.
///
/// The crate that expands this macro needs Rust 1.59 (const parameters with
/// defaults) and the 2018 edition or later. `announce` itself needs 1.57, and so does
/// a crate that only uses a repeater of another crate.
///
/// See [Type context](macro@crate::announce#type-context) for what a `repeater` does.
///
/// [`type_leak::repeater_definition()`]: crate::type_leak::repeater_definition
/// [`type_leak::Projection::key`]: crate::type_leak::Projection::key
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
/// To write your own transformer, use [`announce::helper::transformer`]. The function
/// [`announce::helper::signature_only`] does this rewrite on a `syn::Item`.
///
/// [`announce::helper::transformer`]: fn@helper::transformer
/// [`announce::helper::signature_only`]: fn@helper::signature_only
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
/// [`helper::check_type`] and [`helper::check_trait`] write that bound.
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
/// `repeater` option and [`helper::TypeLeak`] are built on.
///
/// It is the version that `announce-macros` and `announce::helper` use. A macro
/// crate that works with the types announce leaks (for example with
/// [`helper::leak::StableReferrer`]) can name it through `announce`, and so
/// cannot end up with a second, incompatible copy.
///
/// Needs the feature `proc-macro-api`, which is on by default.
///
/// ```
/// let _leaker = announce::type_leak::Leaker::new();
/// ```
#[cfg(feature = "proc-macro-api")]
pub use type_leak;

// The docs of the module are those of `announce_core::helper`, inlined here.
#[cfg(feature = "proc-macro-api")]
#[doc(inline)]
pub use announce_core::helper;

#[cfg(feature = "proc-macro-api")]
pub mod machinery;

#[doc(hidden)]
pub mod __private {
    pub use announce_macros::{__announce_runner, finish, remove, same_context_impl, Capture};

    // The parts of the check of `same_context!` and `LeakFailure::assume_success`. It calls
    // `__announce_ctx` on a `Probe<R>`: inside the item's module the definition's private trait
    // answers `ThisCallInTheModule`; elsewhere only `ContextFallback` is found, after an autoref,
    // and answers `ThisCall`.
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

/// A callback for the chain of a trampoline call: the call must be in the type context of the
/// items it passes, or it does not compile.
///
/// An item announced with `strict = false`, whose types do not resolve outside its module (see
/// [Items that resolve in their module only](macro@crate::announce#items-that-resolve-in-their-module-only)),
/// can be used as written only there: in its module, its function bodies and its submodules that
/// `use super::*`. A caller that wants a clear error elsewhere puts `same_context!` in the chain,
/// in front of the macro that uses the items. It emits a check for each item whose definition
/// recorded a failure and calls the next element with its input unchanged:
///
/// ```
/// mod m {
///     pub struct Local(pub u8);
///
///     #[announce::announce(strict = false)]
///     pub struct Item {
///         pub a: Local,
///     }
///
///     // In the module of `Item`: passes. (`same_context!` is the whole chain here.)
///     Item! { [Item!, announce::same_context!] }
/// }
/// ```
///
/// ```compile_fail,E0277
/// mod m {
///     pub struct Local(pub u8);
///
///     #[announce::announce(strict = false)]
///     pub struct Item {
///         pub a: Local,
///     }
/// }
///
/// // Outside the module: `Local` is not in scope here.
/// m::Item! { [m::Item!, announce::same_context!] }
/// ```
///
/// What decides is the module where the call expands, not how the name of the trampoline got
/// there. For a call in the body of a `macro_rules!` macro that is the module of the invocation,
/// not the module that defines the macro. A module that imports `Item` with `use` is still
/// outside, even when `Local` is in scope in it:
///
/// ```compile_fail,E0277
/// mod m {
///     pub struct Local(pub u8);
///
///     #[announce::announce(strict = false)]
///     pub struct Item {
///         pub a: Local,
///     }
/// }
///
/// mod other {
///     use super::m::*;
///
///     Item! { [Item!, announce::same_context!] }
/// }
/// # fn main() {}
/// ```
///
/// There is one error for each cause, at the type in the definition (all of it underlined),
/// worded like the errors of type-leak, with the call in rustc's note about the bound. The texts
/// need Rust 1.78 (`#[diagnostic::on_unimplemented]`); 1.85 shortens the error:
///
/// ```text
/// error[E0277]: use absolute path: 'Local'
///   --> src/main.rs:6:16
///    |
///  6 |         pub a: Local,
///    |                ^^^^^ relative type, not in scope where `m::Item!` is called
///    |
///    = help: the trait `InModuleOf_Item` is not implemented for `announce::__private::ThisCall`
///    = note: `m::Item` is used outside its module `m`
///    = note: write `Local` with an absolute path (e.g. `crate::Local`), or add `repeater = ..` to the `#[announce]` of `Item`
/// note: required by a bound in `announce_check::Check::used_outside_its_module`
///   --> src/main.rs:11:16
///    |
/// 11 | m::Item! { [m::Item!, announce::same_context!] }
///    |                ^^^^ required by this bound in `Check::used_outside_its_module`
/// ```
///
/// On Rust 1.78 and later the check does not compile in a `#[no_implicit_prelude]` module, which
/// has no `diagnostic` attributes in scope, so leave `same_context!` out of calls there.
///
/// The check is a `const _` item, so `same_context!` works in item and statement position, and in
/// expression position when the call starts with the `(expr)` option
/// (`Item! { (expr) [Item!, announce::same_context!, cb!] }`): the checks go in a block with the
/// value. It does not work in type or pattern position, where other trampoline calls do, not even
/// in the module of the item: rustc rejects the `const _` ("expected a trait, found type" for a
/// type) and says nothing about the context.
///
/// For the same reason the check never goes inside an `impl` or a `trait` block. Put it at
/// module level beside the impl (its answer depends only on the module where the call expands),
/// and call the callback in the impl without it:
///
/// ```text
/// Item! { [Item!, announce::same_context!] }          // module level: the check
/// impl S { Item! { [Item!, my::method_callback!] } }  // the real call, no check
/// ```
///
/// The check sees the items that have arrived at its place in the chain, not ones that a later
/// callback fetches (`Input::gather`), so list the trampolines in front of it. A callback of your
/// own that wants the same check uses `announce::helper::Entry::item_resolved`.
#[macro_export]
macro_rules! same_context {
    ($($input:tt)*) => {
        $crate::__private::same_context_impl! { $crate, $($input)* }
    };
}
