//! Cargo install target for the pinned CrispASR command-line quantizer.

#![cfg_attr(not(test), no_main)]

// Use the native C++ entry point and the platform's argument handling.
#[cfg(not(test))]
#[link(
    name = "parakit_quantizer",
    kind = "static",
    modifiers = "+whole-archive"
)]
extern "C" {}

#[cfg(not(test))]
#[link(name = "parakit_quantizer_ggml", kind = "static")]
#[cfg_attr(any(target_os = "linux", target_env = "gnu"), link(name = "stdc++"))]
#[cfg_attr(target_os = "macos", link(name = "c++"))]
extern "C" {}
