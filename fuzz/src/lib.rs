//! Helpers shared by the serde-saphyr fuzz targets.

pub mod diagnostics;
pub mod options;
pub mod readers;
pub mod value;
pub mod yaml;

use std::path::Path;

/// Declare the libFuzzer entry point of a target from its `fn(&[u8])` check.
///
/// Under `cargo test` the same check becomes a regression test over the
/// tracked inputs of the target, so the seeds also run on stable Rust and
/// without libFuzzer. The target must start with
/// `#![cfg_attr(not(test), no_main)]`.
#[macro_export]
macro_rules! fuzz_entry {
    ($check:ident) => {
        #[cfg(not(test))]
        ::libfuzzer_sys::fuzz_target!(|data: &[u8]| $check(data));

        #[cfg(test)]
        #[test]
        fn seeds_and_reproducers() {
            $crate::replay_tracked_inputs(env!("CARGO_BIN_NAME"), $check);
        }
    };
}

/// Run `check` on the empty input, on every single-byte input, and on every
/// file in `seeds/<target>` and `reproducers/<target>`.
///
/// Short inputs matter because the structured targets read missing control
/// bytes as zero. The name of each file is printed first; the test harness
/// shows it when the check panics.
pub fn replay_tracked_inputs(target: &str, check: impl Fn(&[u8])) {
    check(&[]);
    for byte in 0..=u8::MAX {
        check(&[byte]);
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut seeds = 0;
    for kind in ["seeds", "reproducers"] {
        let directory = root.join(kind).join(target);
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .map(|entry| entry.expect("readable directory entry").path())
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        for path in paths {
            println!("replaying {}", path.display());
            let data = std::fs::read(&path).expect("readable input file");
            check(&data);
            seeds += usize::from(kind == "seeds");
        }
    }
    assert!(seeds > 0, "fuzz/seeds/{target} must contain a seed");
}
