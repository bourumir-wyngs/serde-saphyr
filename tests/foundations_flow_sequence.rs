// Most of this test code is adapted from TheJokr's Cloudflare Foundations reproducer.
// Original: https://github.com/cloudflare/foundations/pull/198#issuecomment-7619911804
// Follow-up: https://github.com/cloudflare/foundations/pull/198#issuecomment-7620224114
// License: https://github.com/cloudflare/foundations#BSD-3-Clause-1-ov-file
//
// BSD 3-Clause License
//
// Copyright (c) 2024, Cloudflare Inc.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
// 1. Redistributions of source code must retain the above copyright notice, this
//    list of conditions and the following disclaimer.
//
// 2. Redistributions in binary form must reproduce the above copyright notice,
//    this list of conditions and the following disclaimer in the documentation
//    and/or other materials provided with the distribution.
//
// 3. Neither the name of the copyright holder nor the names of its
//    contributors may be used to endorse or promote products derived from
//    this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
// FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
// DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
// SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
// CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
// OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

#![cfg(feature = "deserialize")]

use serde::Deserialize;

#[derive(Deserialize)]
struct Config {
    nested: Nested,
}

#[derive(Deserialize)]
struct Nested {
    list_of_vals: Vec<String>,
}

const UNINDENTED: &str = "\
nested:
    list_of_vals: [zDCv08gRwAG0Ndc7tKO4WDSJNwgYz7, aGXBas7tUM74kYsEvICd1sXloTHEg2, mwmbtbbuBmsCsZcJqbmUn0GjBA4Ihq,
  94S9sdothpYFtEIWxvFP9oFxAthXTI, dcn4cjXjCjUQO26Lfyw7MPKX9quKCk, XaEo9aUHDBS5jOuzQrx9emEtLvLd4V,
  eOEPdcD6e4UFH39UuyxhmDe0Kd56QH, dTxflRLHMtE5sHysTkv5lpzvXtsp2w]
";

const INDENTED: &str = "\
nested:
    list_of_vals: [zDCv08gRwAG0Ndc7tKO4WDSJNwgYz7, aGXBas7tUM74kYsEvICd1sXloTHEg2, mwmbtbbuBmsCsZcJqbmUn0GjBA4Ihq,
      94S9sdothpYFtEIWxvFP9oFxAthXTI, dcn4cjXjCjUQO26Lfyw7MPKX9quKCk, XaEo9aUHDBS5jOuzQrx9emEtLvLd4V,
      eOEPdcD6e4UFH39UuyxhmDe0Kd56QH, dTxflRLHMtE5sHysTkv5lpzvXtsp2w]
";

const EXPECTED_VALUES: [&str; 8] = [
    "zDCv08gRwAG0Ndc7tKO4WDSJNwgYz7",
    "aGXBas7tUM74kYsEvICd1sXloTHEg2",
    "mwmbtbbuBmsCsZcJqbmUn0GjBA4Ihq",
    "94S9sdothpYFtEIWxvFP9oFxAthXTI",
    "dcn4cjXjCjUQO26Lfyw7MPKX9quKCk",
    "XaEo9aUHDBS5jOuzQrx9emEtLvLd4V",
    "eOEPdcD6e4UFH39UuyxhmDe0Kd56QH",
    "dTxflRLHMtE5sHysTkv5lpzvXtsp2w",
];

#[test]
fn unindented_flow_sequence() {
    let config: Config = serde_saphyr::from_str(UNINDENTED)
        .expect("flow-sequence continuations indented less than the key should parse");
    assert_eq!(config.nested.list_of_vals, EXPECTED_VALUES);
}

#[test]
fn indented_flow_sequence() {
    let config: Config = serde_saphyr::from_str(INDENTED).unwrap();
    assert_eq!(config.nested.list_of_vals, EXPECTED_VALUES);
}
