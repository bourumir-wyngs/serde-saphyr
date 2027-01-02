# pnpm lockfile benchmark

Run `cargo bench --bench pnpm` from the repository root. CodSpeed picks up
the same Divan target. Each sample deserializes the entire document from
memory into owned Rust types on one thread. The fixture checks run before
timing. pnpm's parallel parsing, allocator and application code are outside
the scope of this measurement.

## Fixture credits

`lockfile-v9.yaml` is an unmodified copy of the
[pnpm testing-utils big fixture](https://github.com/pnpm/pnpm/blob/9d03f9b5e9d31ba1a3fbd1a1166a3e160c3efb9a/pnpm/crates/testing-utils/src/fixtures/big/pnpm-lock.yaml)
(385,189 bytes, Git blob `2862527cf617c89980a1c500cdf2287243bf711a`).
It is renamed here to avoid treating test data as a package manager lockfile.

[KSXGitHub introduced the fixture](https://github.com/pnpm/pacquet/pull/213)
in Pacquet. [Zoltan Kochan updated it to lockfile v9](https://github.com/pnpm/pacquet/pull/243).
[aattilio's benchmark in pnpm#18793](https://github.com/pnpm/pnpm/pull/18793)
inspired this workload. The [upstream MIT license](https://github.com/pnpm/pnpm/blob/9d03f9b5e9d31ba1a3fbd1a1166a3e160c3efb9a/pnpm/LICENSE)
is reproduced in [LICENSE](LICENSE) and applies to the fixture.
