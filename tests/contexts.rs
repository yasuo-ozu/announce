//! The repeater of type-leak 0.9 as a consumer sees it: each leaked type is
//! rewritten with the generics of its own scope, and the re-emitted items use
//! them from a module where the relative types are not in scope.
use announce_tests::defs::contexts::inner::{Flag, Local, G, GC, W};

macro_rules! reemit {
    ($($name:ident = $leaf:ident;)*) => {$(
        mod $name {
            ::announce_tests::defs::contexts::$leaf! {
                [::announce_tests::defs::contexts::$leaf!, ::announce_tests::derive::apply_leak!] M
            }
        }
    )*};
}

reemit! {
    same_text = SameTextTwice;
    const_params = ConstParams;
    const_trait = ConstTrait;
}

struct X;

impl same_text::SameTextTwice for X {
    fn f<X2: Clone>(&self, x: X2) -> GC<X2> {
        GC(x)
    }
    fn g<X2>(&self, x: X2) -> G<X2> {
        G(x)
    }
}

impl const_trait::ConstTrait<true> for X {
    fn flag(&self) -> Flag<true> {
        Flag
    }
    fn pick<const C: char>(&self) -> W<0, true, C, 1> {
        W
    }
}

#[test]
fn a_same_text_in_two_contexts() {
    use same_text::SameTextTwice as _;
    assert_eq!(X.f(3u8), GC(3u8));
    assert_eq!(X.g("s"), G("s"));
}

#[test]
fn const_generics_of_every_primitive_type() {
    let c = const_params::ConstParams::<7, true, 'x', -5> {
        w: W,
        local: Local(1),
    };
    assert_eq!(c.local, Local(1));
    let _: W<7, true, 'x', -5> = c.w;
    // A trait with a `bool` generic, and a method with a `char` one.
    use const_trait::ConstTrait as _;
    let _: Flag<true> = X.flag();
    let _: W<0, true, 'q', 1> = X.pick::<'q'>();
}
