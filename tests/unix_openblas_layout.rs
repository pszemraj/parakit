//! Integration coverage for Unix OpenBLAS layout detection.

mod common;
#[path = "../build/unix_openblas.rs"]
mod unix_openblas;

use unix_openblas::{find_unix_openblas, find_unix_openblas_in};

struct Case {
    name: &'static str,
    target_arch: &'static str,
    files: &'static [&'static str],
    expected: Option<(&'static str, &'static str)>,
}

const CASES: &[Case] = &[
    Case {
        name: "source-install",
        target_arch: "x86_64",
        files: &["include/cblas.h", "lib/libopenblas.so"],
        expected: Some(("include", "lib/libopenblas.so")),
    },
    Case {
        name: "conda-static",
        target_arch: "x86_64",
        files: &["include/openblas/cblas.h", "lib/libopenblas.a"],
        expected: Some(("include/openblas", "lib/libopenblas.a")),
    },
    Case {
        name: "prefer-specific-header-and-first-library-directory",
        target_arch: "x86_64",
        files: &[
            "include/cblas.h",
            "include/openblas-openmp/cblas.h",
            "include/openblas-pthread/cblas.h",
            "lib/x86_64-linux-gnu/libopenblas.so",
            "lib64/libopenblas.so",
        ],
        expected: Some((
            "include/openblas-pthread",
            "lib/x86_64-linux-gnu/libopenblas.so",
        )),
    },
    Case {
        name: "lib64-only",
        target_arch: "x86_64",
        files: &["include/cblas.h", "lib64/libopenblas.so"],
        expected: Some(("include", "lib64/libopenblas.so")),
    },
    Case {
        name: "debian-multiarch",
        target_arch: "x86_64",
        files: &[
            "include/x86_64-linux-gnu/openblas-pthread/cblas.h",
            "lib/x86_64-linux-gnu/libopenblas.so.0",
        ],
        expected: Some((
            "include/x86_64-linux-gnu/openblas-pthread",
            "lib/x86_64-linux-gnu/libopenblas.so.0",
        )),
    },
    Case {
        name: "debian-mixed-multiarch-x86-64",
        target_arch: "x86_64",
        files: &[
            "include/i386-linux-gnu/openblas-pthread/cblas.h",
            "include/x86_64-linux-gnu/openblas-pthread/cblas.h",
            "lib/i386-linux-gnu/libopenblas.so.0",
            "lib/x86_64-linux-gnu/libopenblas.so.0",
        ],
        expected: Some((
            "include/x86_64-linux-gnu/openblas-pthread",
            "lib/x86_64-linux-gnu/libopenblas.so.0",
        )),
    },
    Case {
        name: "debian-mixed-multiarch-x86",
        target_arch: "x86",
        files: &[
            "include/i386-linux-gnu/openblas-pthread/cblas.h",
            "include/x86_64-linux-gnu/openblas-pthread/cblas.h",
            "lib/i386-linux-gnu/libopenblas.so.0",
            "lib/x86_64-linux-gnu/libopenblas.so.0",
        ],
        expected: Some((
            "include/i386-linux-gnu/openblas-pthread",
            "lib/i386-linux-gnu/libopenblas.so.0",
        )),
    },
    Case {
        name: "missing-header",
        target_arch: "x86_64",
        files: &["lib/libopenblas.so"],
        expected: None,
    },
    Case {
        name: "missing-library",
        target_arch: "x86_64",
        files: &["include/cblas.h"],
        expected: None,
    },
];

#[test]
fn detects_common_unix_openblas_layouts() {
    for case in CASES {
        let root =
            common::fixture_root_with_files("unix-openblas-layout-tests", case.name, case.files);
        let found = find_unix_openblas(&root, case.target_arch);

        match case.expected {
            Some((include_dir, library)) => {
                let found = found.unwrap_or_else(|| panic!("{} should be detected", case.name));
                assert_eq!(found.include_dir, root.join(include_dir), "{}", case.name);
                assert_eq!(found.library, root.join(library), "{}", case.name);
            }
            None => assert!(found.is_none(), "{} should be rejected", case.name),
        }
    }
}

#[test]
fn ordered_search_uses_the_first_complete_layout() {
    let root_for = |name: &str, files: &[&str]| {
        common::fixture_root_with_files("unix-openblas-prefix-tests", name, files)
    };
    let files = &["include/cblas.h", "lib/libopenblas.so"];
    let incomplete = root_for("incomplete", &["lib/libopenblas.so"]);
    let first = root_for("first", files);
    let second = root_for("second", files);

    let found = find_unix_openblas_in([&incomplete, &first, &second])
        .expect("find the first usable prefix");
    assert_eq!(found.root, first);
    let found = find_unix_openblas_in([&incomplete, &second, &first])
        .expect("honor a different prefix order");
    assert_eq!(found.root, second);
}
