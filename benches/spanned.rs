//! Run `cargo bench --bench spanned` to compare allocation counts on identical input.
//! Fixed-size arrays keep result storage off the heap. A temporary marker string
//! per element would add 32 allocations to the spanned case.

use divan::{AllocProfiler, Bencher, black_box};
use serde_saphyr::{Spanned, from_str};

// Keep the cost of allocation profiling out of the other benchmark binaries.
#[global_allocator]
static ALLOC: AllocProfiler = AllocProfiler::system();

fn main() {
    divan::main();
}

const COUNT: usize = 32;

#[divan::bench]
fn plain(bencher: Bencher) {
    let yaml = "- 7\n".repeat(COUNT);
    let parse = || from_str::<[u32; COUNT]>(black_box(&yaml)).unwrap();
    assert_eq!(parse(), [7; COUNT]);
    bencher.bench(parse);
}

#[divan::bench]
fn spanned(bencher: Bencher) {
    let yaml = "- 7\n".repeat(COUNT);
    let parse = || from_str::<[Spanned<u32>; COUNT]>(black_box(&yaml)).unwrap();
    for (i, item) in parse().iter().enumerate() {
        assert_eq!(item.value, 7);
        assert_eq!(item.referenced.line(), i as u64 + 1);
        assert_eq!(item.defined, item.referenced);
    }
    bencher.bench(parse);
}
