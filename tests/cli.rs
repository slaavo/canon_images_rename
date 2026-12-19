use std::{fs, path::Path, process::Command};

fn cli(input: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_canon-rename"));
    cmd.arg(input).env("PATH", "");
    cmd
}

fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&((body.len() + 8) as u32).to_be_bytes()[..], kind, body].concat()
}

fn cr3() -> Vec<u8> {
    // Little-endian CMT2 TIFF, one ASCII entry pointing at offset 26.
    let tiff =
        b"II*\0\x08\0\0\0\x01\0\x03\x90\x02\0\x14\0\0\0\x1a\0\0\0\0\0\0\x002024:02:29 12:34:56\0";
    let mut uuid = 0x85c0b687820f11e08111f4ce462b6a48u128
        .to_be_bytes()
        .to_vec();
    uuid.extend(atom(b"CMT2", tiff));
    [atom(b"ftyp", b"crx "), atom(b"moov", &atom(b"uuid", &uuid))].concat()
}

#[test]
fn preview_then_move_raw_with_duplicate() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path();
    let src = input.join("IMG.CR3");
    fs::write(&src, cr3()).unwrap();
    let day = input.join("2024_02_29");
    let preview = cli(input).arg("-d").output().unwrap();
    assert!(preview.status.success());
    assert!(
        String::from_utf8(preview.stdout)
            .unwrap()
            .ends_with("2024_02_29_123456_IMG.CR3\n")
    );
    assert!(!day.exists());
    fs::create_dir_all(day.join("!orig")).unwrap();
    let existing = day.join("!orig/2024_02_29_123456_IMG.CR3");
    fs::write(&existing, b"keep").unwrap();
    assert!(cli(input).arg("-r").status().unwrap().success());
    assert_eq!(fs::read(existing).unwrap(), b"keep");
    assert_eq!(
        fs::read(day.join("!orig/2024_02_29_123456_IMG_2.CR3")).unwrap(),
        cr3()
    );
    assert!(day.join("!jpg").is_dir());
    assert!(!src.exists());
}

#[test]
fn big_endian_jpeg() {
    let dir = tempfile::tempdir().unwrap();
    let tiff=b"MM\0*\0\0\0\x08\0\x01\x87\x69\0\x04\0\0\0\x01\0\0\0\x1a\0\0\0\0\0\x01\x90\x03\0\x02\0\0\0\x14\0\0\0\x2c\0\0\0\x002023:01:02 03:04:05\0";
    let mut jpeg = b"\xff\xd8\xff\xe1".to_vec();
    jpeg.extend(((tiff.len() + 8) as u16).to_be_bytes());
    jpeg.extend(b"Exif\0\0");
    jpeg.extend(tiff);
    fs::write(dir.path().join("Łódź.JpEg"), jpeg).unwrap();
    assert!(cli(dir.path()).status().unwrap().success());
    assert!(
        dir.path()
            .join("2023_01_02/!orig/2023_01_02_030405_Łódź.JpEg")
            .exists()
    );
}

#[test]
fn fallback_failure_blocks_all_moves() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path();
    fs::write(input.join("good.cr3"), cr3()).unwrap();
    fs::write(input.join("bad.cr3"), &cr3()[..48]).unwrap();
    assert_eq!(cli(input).status().unwrap().code(), Some(1));
    assert!(input.join("good.cr3").exists());
    assert!(input.join("bad.cr3").exists());
    assert!(!input.join("2024_02_29").exists());
}

#[test]
fn rejects_nested_output_and_invalid_workers() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path();
    assert_eq!(
        cli(input)
            .arg("-o")
            .arg(input.join("a/b"))
            .status()
            .unwrap()
            .code(),
        Some(1)
    );
    for n in ["0", "65"] {
        assert_eq!(cli(input).args(["-w", n]).status().unwrap().code(), Some(2));
    }
}

#[cfg(unix)]
#[test]
fn skips_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("missing", dir.path().join("test.jpg")).unwrap();
    assert!(cli(dir.path()).status().unwrap().success());
}

#[test]
fn copy_preserves_source_and_allocates_independent_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input");
    let output = dir.path().join("output");
    fs::create_dir(&input).unwrap();
    let src = input.join("IMG.CR3");
    fs::write(&src, cr3()).unwrap();
    let run = |args: &[&str]| {
        let result = cli(&input)
            .args(args)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        result
    };
    run(&["-c", "-d"]);
    assert!(!output.exists());
    let first = run(&["--copy"]);
    assert!(String::from_utf8_lossy(&first.stderr).contains("Copied: 1"));
    let day = output.join("2024_02_29");
    let dst = day.join("2024_02_29_123456_IMG.CR3");
    assert_eq!(fs::read(&dst).unwrap(), cr3());
    assert!(!same_file::is_same_file(&src, &dst).unwrap());
    fs::write(&dst, b"edited").unwrap();
    run(&["-c"]);
    assert_eq!(fs::read(&src).unwrap(), cr3());
    assert_eq!(fs::read(dst).unwrap(), b"edited");
    assert_eq!(
        fs::read(day.join("2024_02_29_123456_IMG_2.CR3")).unwrap(),
        cr3()
    );
}
