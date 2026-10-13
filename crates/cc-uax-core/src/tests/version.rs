use crate::version::{RELEASES, SUPPORTED_FILE_VERSION_FLOOR, ue4, ue5};

#[test]
fn generated_release_table_matches_the_documented_file_versions() {
    // The FileVersionUE5 each release writes, as CLAUDE.md states it; -1 where
    // the release has no UE5 version enum.
    let documented = [
        ((4, 0), -1),
        ((4, 1), -1),
        ((4, 2), -1),
        ((4, 3), -1),
        ((4, 4), -1),
        ((4, 5), -1),
        ((4, 6), -1),
        ((4, 7), -1),
        ((4, 8), -1),
        ((4, 9), -1),
        ((4, 10), -1),
        ((4, 11), -1),
        ((4, 12), -1),
        ((4, 13), -1),
        ((4, 14), -1),
        ((4, 15), -1),
        ((4, 16), -1),
        ((4, 17), -1),
        ((4, 18), -1),
        ((4, 19), -1),
        ((4, 20), -1),
        ((4, 21), -1),
        ((4, 22), -1),
        ((4, 23), -1),
        ((4, 24), -1),
        ((4, 25), -1),
        ((4, 26), -1),
        ((4, 27), -1),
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
fn generated_release_table_matches_the_documented_ue4_file_versions() {
    // The FileVersionUE4 each release writes.
    let documented = [
        ((4, 0), 342),
        ((4, 1), 352),
        ((4, 2), 363),
        ((4, 3), 382),
        ((4, 4), 385),
        ((4, 5), 401),
        ((4, 6), 413),
        ((4, 7), 434),
        ((4, 8), 451),
        ((4, 9), 482),
        ((4, 10), 482),
        ((4, 11), 498),
        ((4, 12), 504),
        ((4, 13), 505),
        ((4, 14), 508),
        ((4, 15), 510),
        ((4, 16), 513),
        ((4, 17), 513),
        ((4, 18), 514),
        ((4, 19), 516),
        ((4, 20), 516),
        ((4, 21), 517),
        ((4, 22), 517),
        ((4, 23), 517),
        ((4, 24), 518),
        ((4, 25), 518),
        ((4, 26), 522),
        ((4, 27), 522),
        ((5, 0), 522),
        ((5, 1), 522),
        ((5, 2), 522),
        ((5, 3), 522),
        ((5, 4), 522),
        ((5, 5), 522),
        ((5, 6), 522),
        ((5, 7), 522),
        ((5, 8), 522),
    ];
    let generated: Vec<_> = RELEASES
        .iter()
        .copied()
        .zip(ue4::LATEST_BY_RELEASE)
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
