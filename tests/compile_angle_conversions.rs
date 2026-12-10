#![cfg(feature = "deserialize")]
// trybuild needs a host Cargo process.
#![cfg(not(any(target_os = "wasi", miri)))]

#[test]
fn literal_angle_conversions_require_robotics() {
    let t = trybuild::TestCases::new();
    if cfg!(feature = "robotics") {
        t.pass("tests/ui/angle_conversions.rs");
    } else {
        t.compile_fail("tests/ui/angle_conversions.rs");
    }
}
