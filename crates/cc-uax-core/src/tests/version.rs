use crate::version::{RELEASES, SUPPORTED_FILE_VERSION_FLOOR, ue5};

#[test]
fn generated_release_table_matches_the_documented_file_versions() {
    // The FileVersionUE5 each release writes, as CLAUDE.md states it.
    let documented = [
        ((5, 0), 1004),
        ((5, 1), 1008),
        ((5, 2), 1009),
        ((5, 3), 1009),
        ((5, 4), 1012),
        ((5, 5), 1013),
        ((5, 6), 1017),
        ((5, 7), 1018),
        ((5, 8), 1018),
    ];
    let generated: Vec<_> = RELEASES
        .iter()
        .copied()
        .zip(ue5::LATEST_BY_RELEASE)
        .collect();
    assert_eq!(generated, documented);
}

#[test]
fn accepted_window_runs_from_the_first_ue5_version_to_the_newest_release() {
    assert_eq!(SUPPORTED_FILE_VERSION_FLOOR, ue5::INITIAL_VERSION);
    assert_eq!(ue5::INITIAL_VERSION, 1000);
    assert_eq!(
        ue5::AUTOMATIC_VERSION,
        ue5::LATEST_BY_RELEASE[RELEASES.len() - 1]
    );
}
