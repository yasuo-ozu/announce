// The derive-named mocks: each trampoline answers with its mock, and the names
// (trampolines in the macro namespace) do not take `#[derive(..)]` away.

macro_rules! mocked {
    (@announce_format "2" [$($l:tt)*] $($p:ident)? $(:: $s:ident)* ! => [mock($($m:tt)*)] { $($item:tt)* }) => {
        stringify!($($m)*)
    };
}

#[test]
fn derive_named_trampolines() {
    assert_eq!(
        announce_std::clone::Clone! { [announce_std::clone::Clone!, mocked!] },
        ":: core :: clone :: Clone"
    );
    assert_eq!(
        announce_std::cmp::PartialEq! { [announce_std::cmp::PartialEq!, mocked!] },
        ":: core :: cmp :: PartialEq"
    );
    assert_eq!(
        announce_std::cmp::Eq! { [announce_std::cmp::Eq!, mocked!] },
        ":: core :: cmp :: Eq"
    );
    assert_eq!(
        announce_std::cmp::PartialOrd! { [announce_std::cmp::PartialOrd!, mocked!] },
        ":: core :: cmp :: PartialOrd"
    );
    assert_eq!(
        announce_std::cmp::Ord! { [announce_std::cmp::Ord!, mocked!] },
        ":: core :: cmp :: Ord"
    );
    assert_eq!(
        announce_std::default::Default! { [announce_std::default::Default!, mocked!] },
        ":: core :: default :: Default"
    );
    assert_eq!(
        announce_std::marker::Copy! { [announce_std::marker::Copy!, mocked!] },
        ":: core :: marker :: Copy"
    );
    assert_eq!(
        announce_std::hash::Hash! { [announce_std::hash::Hash!, mocked!] },
        ":: core :: hash :: Hash"
    );
}

mod glob_imports {
    #![allow(unused_imports)]
    use announce_std::clone::*;
    use announce_std::cmp::*;
    use announce_std::default::*;
    use announce_std::fmt::*;
    use announce_std::hash::*;
    use announce_std::marker::*;

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Debug, Hash)]
    pub struct S(pub u8);

    pub fn bound<T: Clone + Copy + Ord + Default + Debug + Hash>(_: T) {}
}

mod single_imports {
    use announce_std::clone::Clone;
    use announce_std::cmp::{Eq, Ord, PartialEq, PartialOrd};
    use announce_std::default::Default;

    #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
    pub struct S(pub u8);

    pub fn bound<T: Clone + Ord + Default>(_: T) {}
}

#[test]
fn derives_beside_the_mock_names() {
    glob_imports::bound(glob_imports::S::default());
    single_imports::bound(single_imports::S::default());
}
