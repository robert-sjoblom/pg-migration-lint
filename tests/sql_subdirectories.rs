use std::fs;

use pg_migration_lint::input::sql::SqlLoader;

/// A migrations path is scanned with its subdirectories, and the files of
/// all directories are loaded together (issue #466).
#[test]
fn test_load_descends_into_subdirectories() {
    let dir = tempfile::tempdir().expect("Failed to create temp dir");
    let nested = dir.path().join("2024");
    fs::create_dir(&nested).expect("mkdir");
    fs::write(dir.path().join("V001__a.sql"), "SELECT 1;").expect("write");
    fs::write(nested.join("V002__b.sql"), "SELECT 2;").expect("write");

    let history = SqlLoader::default()
        .load(&[dir.path().to_path_buf()])
        .expect("load failed");
    assert_eq!(
        history.units.len(),
        2,
        "subdirectory file not collected: {:?}",
        history.units.iter().map(|u| &u.source_file).collect::<Vec<_>>()
    );
    assert!(
        history
            .units
            .iter()
            .any(|u| u.source_file.ends_with("2024/V002__b.sql")),
        "subdirectory file not loaded"
    );
}

/// Files of all directories are ordered together by filename, so a nested
/// `V2` replays before a top-level `V10` (natural order, not path order).
#[test]
fn test_load_orders_subdirectory_files_by_filename() {
    let dir = tempfile::tempdir().expect("Failed to create temp dir");
    let nested = dir.path().join("2024");
    fs::create_dir(&nested).expect("mkdir");
    fs::write(dir.path().join("V10__top.sql"), "SELECT 1;").expect("write");
    fs::write(nested.join("V2__nested.sql"), "SELECT 2;").expect("write");

    let history = SqlLoader::default()
        .load(&[dir.path().to_path_buf()])
        .expect("load failed");
    let ids: Vec<&str> = history.units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, ["V2__nested.sql", "V10__top.sql"], "wrong replay order");
}

/// A symbolic link back to an ancestor directory is not followed, so the
/// walk terminates and each file is loaded once.
#[cfg(unix)]
#[test]
fn test_load_does_not_follow_symlink_cycles() {
    let dir = tempfile::tempdir().expect("Failed to create temp dir");
    let nested = dir.path().join("2024");
    fs::create_dir(&nested).expect("mkdir");
    fs::write(dir.path().join("V001__a.sql"), "SELECT 1;").expect("write");
    fs::write(nested.join("V002__b.sql"), "SELECT 2;").expect("write");
    std::os::unix::fs::symlink(dir.path(), nested.join("loop")).expect("symlink");

    let history = SqlLoader::default()
        .load(&[dir.path().to_path_buf()])
        .expect("load failed");
    assert_eq!(
        history.units.len(),
        2,
        "symlink cycle loaded files more than once or looped: {:?}",
        history.units.iter().map(|u| &u.source_file).collect::<Vec<_>>()
    );
}
