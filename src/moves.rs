use std::{
    fs::{self, File, FileTimes},
    io,
    path::Path,
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename(src: &Path, dst: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(CWD, src, CWD, dst, RenameFlags::NOREPLACE) {
        Err(Errno::NOSYS | Errno::INVAL | Errno::NOTSUP) => Err(io::ErrorKind::Unsupported.into()),
        result => result.map_err(Into::into),
    }
}

#[cfg(windows)]
fn rename(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (a, b) = (wide(src), wide(dst));
    // Both buffers are NUL-terminated and live through the call. MoveFileExW
    // refuses existing destinations. Avoid implicit cross-volume copies.
    let ok =
        unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(a.as_ptr(), b.as_ptr(), 0) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn rename(_src: &Path, _dst: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    match rename(src, dst) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::CrossesDevices | io::ErrorKind::Unsupported
            ) =>
        {
            copy_move(src, dst)
        }
        result => result,
    }
}

pub fn copy_file(src: &Path, dst: &Path) -> io::Result<File> {
    use same_file::Handle;
    let mut input = File::open(src)?;
    let meta = input.metadata()?;
    let mut tmp = tempfile::NamedTempFile::new_in(dst.parent().unwrap())?;
    if io::copy(&mut input, tmp.as_file_mut())? != meta.len() {
        return Err(io::Error::other("Source size changed during copy"));
    }
    tmp.as_file().set_times(
        FileTimes::new()
            .set_modified(meta.modified()?)
            .set_accessed(meta.accessed()?),
    )?;
    tmp.as_file().set_permissions(meta.permissions())?;
    tmp.as_file().sync_all()?;
    if Handle::from_file(input)? != Handle::from_path(src)? {
        return Err(io::Error::other("Source replaced during copy"));
    }
    tmp.persist_noclobber(dst).map_err(|e| e.error)
}

fn copy_move(src: &Path, dst: &Path) -> io::Result<()> {
    use same_file::Handle;
    let published = copy_file(src, dst)?;
    if let Err(e) = fs::remove_file(src) {
        if Handle::from_file(published)? == Handle::from_path(dst)? {
            fs::remove_file(dst)?;
        }
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_late_collision_and_preserves_original() {
        let folder = tempfile::tempdir().unwrap();
        let a = folder.path().join("source");
        let b = folder.path().join("dest");
        fs::write(&a, b"source").unwrap();
        fs::write(&b, b"existing").unwrap();
        assert!(move_file(&a, &b).is_err());
        assert!(copy_file(&a, &b).is_err());
        assert!(copy_move(&a, &b).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"existing");
        fs::remove_file(&b).unwrap();
        copy_move(&a, &b).unwrap();
        assert_eq!(fs::read(b).unwrap(), b"source");
        assert!(!a.exists());
    }
}
