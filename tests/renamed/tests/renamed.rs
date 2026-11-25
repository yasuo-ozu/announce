macro_rules! capture {
    (@announce_format "1" [$($l:tt)*] $($t:tt)*) => { pub const OUT: &str = stringify!($($t)*); };
}
mod a {
    ::announce_test_renamed::Plain! { [::announce_test_renamed::Plain!, capture!] }
}
mod b {
    ::announce_test_renamed::WithRepeater! { [::announce_test_renamed::WithRepeater!, capture!] }
}
mod c {
    ::announce_test_renamed::MarkedMock! { [::announce_test_renamed::MarkedMock!, capture!] }
}

fn assert_marker<T: ?Sized + ann::Announce>() {}

#[test]
fn announce_option_with_a_renamed_dependency() {
    assert!(a::OUT.contains("struct Plain"));
    assert!(b::OUT.contains("type_leak"));
    assert!(c::OUT.contains("mock"));
    assert_marker::<announce_test_renamed::Plain>();
    assert_marker::<dyn announce_test_renamed::Marked>();
}

mod with_derive {
    ::announce_test_renamed::WithDerive! { [::announce_test_renamed::WithDerive!, capture!] }
}

#[test]
fn an_item_with_a_derive_goes_through_the_renamed_runner() {
    assert_marker::<announce_test_renamed::WithDerive>();
    assert!(with_derive::OUT.contains("struct WithDerive"));
    // The path is used as it is written.
    fn spy<T: ?Sized + announce_test_renamed::spy::Announce>() {}
    spy::<announce_test_renamed::ViaSpy>();
}

mod checked {
    ::announce_test_renamed::WithCheck! { [::announce_test_renamed::WithCheck!, capture!] }
}

#[test]
fn the_attribute_query_goes_through_the_renamed_dependency() {
    let out: String = checked::OUT.split_whitespace().collect();
    assert!(
        out.contains("[$crate::rename_check,attrs(renamed_attr)]")
            || out.contains("[rename_check,attrs(renamed_attr)]"),
        "{}",
        out
    );
    assert!(out.contains("#[renamed_attr(x)]"), "{}", out);
    // The item was emitted without the attribute.
    let w = announce_test_renamed::WithCheck { a: 1 };
    assert_eq!(w.a, 1);
}

#[test]
fn the_item_with_a_fragment_goes_through_the_renamed_splice() {
    let x: announce_test_renamed::WithGroup = &5u8;
    assert!(x.is::<u8>());
    let x: announce_test_renamed::bare::WithGroup = &5u8;
    assert!(x.is::<u8>());
}
