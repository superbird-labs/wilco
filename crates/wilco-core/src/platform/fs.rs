//! The few file and system calls that differ per OS.
use std::io;
use std::path::{Path, PathBuf};

/// Where Wilco keeps its sockets, pid and state files while it runs. Linux: a non-empty
/// `$XDG_RUNTIME_DIR`. Elsewhere: `<cache>/wilco/run`, made private.
pub fn runtime_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        runtime_dir_of(std::env::var_os("XDG_RUNTIME_DIR"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let d = dirs::cache_dir()?.join("wilco").join("run");
        std::fs::create_dir_all(&d).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).ok()?;
        }
        Some(d)
    }
}

#[cfg(target_os = "linux")]
fn runtime_dir_of(xdg: Option<std::ffi::OsString>) -> Option<PathBuf> {
    xdg.filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// Makes folder `p` that only this user can open (0700 on unix).
pub fn private_dir(p: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(p)
    }
    #[cfg(windows)]
    {
        std::fs::create_dir(p)
    }
}

/// Gives an unpacked file its run permission: the archive's mode, never more than 0755.
/// Without one it stays as unpacked on Linux, and is 0755 on a Mac. Nothing on Windows.
pub fn set_runnable(p: &Path, zip_mode: Option<u32>) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = match zip_mode {
            Some(m) => m,
            None if cfg!(target_os = "linux") => return Ok(()),
            None => 0o755,
        } & 0o755;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        let _ = (p, zip_mode);
        Ok(())
    }
}

/// A moment on the person's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
}

/// Second `secs` since 1970 on the person's clock.
#[cfg(windows)]
pub fn local_time(secs: i64) -> LocalTime {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // 100 ns steps since 1601
    let t = (secs + 11_644_473_600).max(0) as u64 * 10_000_000;
    let ft = FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).is_err() {
            here = utc;
        }
    }
    LocalTime {
        year: here.wYear.into(),
        month: here.wMonth.into(),
        day: here.wDay.into(),
        hour: here.wHour.into(),
        min: here.wMinute.into(),
        sec: here.wSecond.into(),
    }
}

/// Second `secs` since 1970 on the person's clock.
#[cfg(unix)]
pub fn local_time(secs: i64) -> LocalTime {
    let t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    LocalTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        min: tm.tm_min as u32,
        sec: tm.tm_sec as u32,
    }
}

/// Free bytes on the disk that holds `p`, for this user.
#[cfg(unix)]
pub fn free_space(p: &Path) -> io::Result<u64> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes().to_vec())?;
    let mut v: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut v) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((v.f_bavail as u64).saturating_mul(v.f_frsize as u64))
}

/// Free bytes on the disk that holds `p`, for this user.
#[cfg(windows)]
pub fn free_space(p: &Path) -> io::Result<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut free = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            &windows::core::HSTRING::from(p),
            Some(&mut free),
            None,
            None,
        )
    }
    .map_err(io::Error::other)?;
    Ok(free)
}

/// Creates file `p` that only this user can read, never replacing or following anything there.
pub fn create_private(p: &Path) -> io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    o.open(p)
}

/// What [`open_no_follow`] says of a link.
pub const LINK: &str = "It is a link, and Wilco opens no file through a link.";

/// A path git (or the system) gave as bytes: any bytes on unix, UTF-8 on Windows.
pub fn path_from_bytes(b: &[u8]) -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b));
    #[cfg(windows)]
    PathBuf::from(String::from_utf8_lossy(b).into_owned())
}

/// `p` as bytes, as git takes paths: any bytes on unix, UTF-8 with `/` on Windows.
pub fn path_to_bytes(p: &Path) -> std::borrow::Cow<'_, [u8]> {
    #[cfg(unix)]
    return std::borrow::Cow::Borrowed(
        <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::as_bytes(p.as_os_str()),
    );
    #[cfg(windows)]
    std::borrow::Cow::Owned(p.to_string_lossy().replace('\\', "/").into_bytes())
}

/// What `p` itself is (never through a link at its end), the same while it is not replaced:
/// (device, inode), or (volume, file index) on Windows.
pub fn file_id(p: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(p)
            .ok()
            .map(|m| (m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let f = std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(p)
            .ok()?;
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut i) }.ok()?;
        let index = (u64::from(i.nFileIndexHigh) << 32) | u64::from(i.nFileIndexLow);
        Some((u64::from(i.dwVolumeSerialNumber), index))
    }
}

/// Opens file `p` to read, never through a link at its end: a symlink, or a reparse point (a
/// junction, a symlink) on Windows, is refused.
pub fn open_no_follow(p: &Path) -> io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW);
        o.open(p)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        // the reparse point itself is opened (a folder's too), and then refused
        o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0);
        let f = o.open(p)?;
        if f.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::Error::other(LINK));
        }
        Ok(f)
    }
}

/// Moves `from` to `to` in one step, never over anything already at `to` (AlreadyExists).
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
        let (a, b) = (c(from)?, c(to)?);
        // SAFETY: two NUL-ended paths that live across the call
        #[cfg(target_os = "linux")]
        let moved = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        // SAFETY: as above
        #[cfg(target_os = "macos")]
        let moved = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
        match moved {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
        let w = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
        let (a, b) = (w(from), w(to));
        // no MOVEFILE_REPLACE_EXISTING: a file there makes it fail
        // SAFETY: two NUL-ended wide paths that live across the call
        unsafe {
            MoveFileExW(
                windows::core::PCWSTR(a.as_ptr()),
                windows::core::PCWSTR(b.as_ptr()),
                MOVE_FILE_FLAGS(0),
            )
        }
        .map_err(|e| match e.code().0 as u32 & 0xFFFF {
            // ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS
            183 | 80 => io::Error::from(io::ErrorKind::AlreadyExists),
            _ => io::Error::other(e),
        })
    }
}

/// Opens `p` (a file, a folder or a link) in the person's own app for it, without waiting;
/// the opener is reaped when it closes.
pub fn open_path(p: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let opener = "xdg-open";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(windows)]
    let opener = "explorer.exe";
    let mut cmd = std::process::Command::new(opener);
    cmd.arg(p)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // Wilco's job would close the person's window with Wilco; a job that allows no breakaway
    // (one Wilco was started in) refuses the flag, and then it opens without it
    #[cfg(windows)]
    let spawned = {
        use std::os::windows::process::CommandExt;
        let away = windows::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB.0;
        use crate::platform::process::spawn;
        match spawn(cmd.creation_flags(away)) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => spawn(cmd.creation_flags(0)),
            r => r,
        }
    };
    #[cfg(not(windows))]
    let spawned = crate::platform::process::spawn(&mut cmd);
    spawned.map(|mut c| drop(std::thread::spawn(move || c.wait())))
}

/// The names in folder `dir` (no `.` or `..`), read through the open folder, never by path.
#[cfg(unix)]
pub fn names_in(dir: &std::fs::File) -> io::Result<Vec<std::ffi::OsString>> {
    use std::os::fd::IntoRawFd;
    use std::os::unix::ffi::OsStrExt;
    // fdopendir takes the descriptor: a copy, so `dir` stays open
    let fd = dir.try_clone()?.into_raw_fd();
    // SAFETY: a descriptor this owns, handed to the stream that closes it
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let e = io::Error::last_os_error();
        // SAFETY: still ours, as fdopendir failed
        unsafe { libc::close(fd) };
        return Err(e);
    }
    // a copy shares the folder's read position: from the start, whatever read it before
    // SAFETY: an open stream
    unsafe { libc::rewinddir(stream) };
    let mut names = vec![];
    loop {
        // SAFETY: an open stream; the entry is read before the next call
        let e = unsafe { libc::readdir(stream) };
        if e.is_null() {
            break;
        }
        // SAFETY: d_name ends with a NUL
        let name = unsafe { std::ffi::CStr::from_ptr((*e).d_name.as_ptr()) };
        if !matches!(name.to_bytes(), b"." | b"..") {
            names.push(std::ffi::OsStr::from_bytes(name.to_bytes()).to_os_string());
        }
    }
    // SAFETY: the stream opened above, closed once
    unsafe { libc::closedir(stream) };
    Ok(names)
}

/// Where the open file `f` is now, as the system names it (links resolved).
#[cfg(unix)]
pub fn path_of(f: &impl std::os::fd::AsRawFd) -> io::Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH fills at most PATH_MAX bytes, NUL included
        if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(std::ffi::OsStr::from_bytes(&buf[..n]).into())
    }
}

/// Sets a file's or a folder's modified time. On Windows a plain open is read-only and
/// opens no folder, and both refuse it.
pub fn set_modified(p: &std::path::Path, t: std::time::SystemTime) -> std::io::Result<()> {
    #[cfg(windows)]
    let f = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES; FILE_FLAG_BACKUP_SEMANTICS, which opens a folder
        std::fs::File::options()
            .access_mode(0x100)
            .custom_flags(0x0200_0000)
            .open(p)?
    };
    #[cfg(not(windows))]
    let f = std::fs::File::open(p)?;
    f.set_modified(t)
}

/// A relative path with `/` between its parts on every OS, as `~/…` is shown.
pub fn slashed(p: &std::path::Path) -> String {
    let parts: Vec<_> = p
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

/// `p` with every link resolved, as `canonicalize` gives it, but on Windows without the
/// `\\?\` prefix where the plain form names the same file: git and most tools cannot read it.
pub fn canonical(p: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    dunce::canonicalize(p)
}

#[cfg(test)]
mod tests {

    #[cfg(unix)]
    #[test]
    fn a_folder_is_listed_and_named_through_its_descriptor() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("d");
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("a"), "").unwrap();
        std::os::unix::fs::symlink("/", d.join("l")).unwrap();
        let held = std::fs::File::open(&d).unwrap();
        let mut n = names_in(&held).unwrap();
        n.sort();
        assert_eq!(n, ["a", "l"]);
        assert_eq!(
            names_in(&held).unwrap().len(),
            2,
            "the folder stays open and listable"
        );
        // moved: the descriptor still names where it is now
        let moved = t.path().join("moved");
        std::fs::rename(&d, &moved).unwrap();
        assert_eq!(path_of(&held).unwrap(), moved.canonicalize().unwrap());
    }
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("f"), "x").unwrap();
        std::os::unix::fs::symlink(t.path().join("f"), t.path().join("l")).unwrap();
        assert!(open_no_follow(&t.path().join("l")).is_err());
        assert!(open_no_follow(&t.path().join("f")).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn a_reparse_point_is_never_followed() {
        use crate::platform::process::HeldStart;
        let t = tempfile::tempdir().unwrap();
        let (d, j) = (t.path().join("d"), t.path().join("j"));
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("f"), "x").unwrap();
        let made = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&j)
            .arg(&d)
            .output_held()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let e = open_no_follow(&j).unwrap_err();
        assert_eq!(e.to_string(), LINK);
        assert!(open_no_follow(&d.join("f")).is_ok());
    }

    #[test]
    fn rename_no_replace_never_overwrites() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::write(&a, "new").unwrap();
        std::fs::write(&b, "kept").unwrap();
        let e = rename_no_replace(&a, &b).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "kept");
        // a folder moves whole when nothing is there
        let (d, e) = (t.path().join("d"), t.path().join("e"));
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("f"), "x").unwrap();
        rename_no_replace(&d, &e).unwrap();
        assert!(!d.exists() && e.join("f").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_private_dir_is_only_ours() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("mine");
        private_dir(&p).unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn runnable_keeps_only_the_run_bits_we_allow() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        // an entry with no unix mode: as it was unpacked on Linux, runnable elsewhere
        let none = if cfg!(target_os = "linux") {
            0o644
        } else {
            0o755
        };
        for (zip_mode, want) in [(Some(0o4777), 0o755), (Some(0o644), 0o644), (None, none)] {
            let p = t.path().join("f");
            let _ = std::fs::remove_file(&p);
            std::fs::write(&p, "x").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
            set_runnable(&p, zip_mode).unwrap();
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o7777, want, "{zip_mode:?}");
        }
    }

    // TZ and tzset are unix: Windows reads its zone from the system
    #[cfg(unix)]
    #[test]
    fn local_time_of_a_known_second() {
        extern "C" {
            fn tzset();
        }
        std::env::set_var("TZ", "UTC");
        unsafe { tzset() };
        assert_eq!(
            local_time(1_766_188_800),
            LocalTime {
                year: 2025,
                month: 12,
                day: 20,
                hour: 0,
                min: 0,
                sec: 0
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn local_time_is_within_a_day_of_utc() {
        // 2025-12-20 00:00 UTC: every zone is between 12h behind and 14h ahead
        let t = local_time(1_766_188_800);
        assert_eq!((t.year, t.month), (2025, 12));
        assert!(
            (t.day == 19 && t.hour >= 12) || (t.day == 20 && t.hour <= 14),
            "{t:?}"
        );
        assert_eq!(t.sec, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runtime_dir_is_xdg_runtime_dir_on_linux() {
        // the variable itself is not set here: other tests read it at the same time
        assert_eq!(runtime_dir_of(Some("/r".into())), Some(PathBuf::from("/r")));
        assert_eq!(runtime_dir_of(Some("".into())), None);
        assert_eq!(runtime_dir_of(None), None);
    }

    #[test]
    fn create_private_never_replaces() {
        use std::io::Write;
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("secret");
        create_private(&p).unwrap().write_all(b"mine").unwrap();
        let again = create_private(&p).unwrap_err();
        assert_eq!(again.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&p).unwrap(), b"mine");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn free_space_of_a_temp_dir_is_more_than_nothing() {
        assert!(free_space(&std::env::temp_dir()).unwrap() > 0);
    }
}
