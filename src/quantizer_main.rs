//! Cargo install target for the pinned CrispASR command-line quantizer.

#![no_main]

// Keep the upstream C++ main and its native command-line argument handling.
#[link(
    name = "parakit_quantizer",
    kind = "static",
    modifiers = "+whole-archive"
)]
#[link(name = "ggml-base", kind = "static")]
#[cfg_attr(any(target_os = "linux", target_env = "gnu"), link(name = "stdc++"))]
#[cfg_attr(target_os = "macos", link(name = "c++"))]
extern "C" {}
