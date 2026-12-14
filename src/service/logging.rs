//! Opt-in serve diagnostics only. Never capture CLI stdout (it can contain keys).
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};

use file_rotate::{
    ContentLimit, FileRotate,
    compression::Compression,
    suffix::{AppendTimestamp, FileLimit, SuffixScheme, TimestampSuffix},
};

const FILE_BYTES: usize = 50 * 1024 * 1024;
const FILES: usize = 10;
const MAX_AGE: Duration = Duration::from_secs(14 * 24 * 3600);
const DAY: Duration = Duration::from_secs(24 * 3600);
static LOG: Mutex<Option<ServiceLog>> = Mutex::new(None);

struct CountAndAge {
    count: AppendTimestamp,
    age: AppendTimestamp,
}
impl CountAndAge {
    fn new(files: usize) -> Self {
        Self {
            count: AppendTimestamp::default(FileLimit::MaxFiles(files - 1)),
            age: AppendTimestamp::default(FileLimit::Age(MAX_AGE)),
        }
    }
}
impl SuffixScheme for CountAndAge {
    type Repr = TimestampSuffix;
    fn rotate_file(
        &mut self,
        path: &Path,
        newest: Option<&Self::Repr>,
        suffix: &Option<Self::Repr>,
    ) -> io::Result<Self::Repr> {
        self.count.rotate_file(path, newest, suffix)
    }
    fn parse(&self, suffix: &str) -> Option<Self::Repr> {
        self.count.parse(suffix)
    }
    fn too_old(&self, suffix: &Self::Repr, number: usize) -> bool {
        self.count.too_old(suffix, number) || self.age.too_old(suffix, number)
    }
}

struct ServiceLog {
    writer: FileRotate<CountAndAge>,
    directory: PathBuf,
    rotated: SystemTime,
    bytes: usize,
    length: usize,
    _lease: File,
}
impl ServiceLog {
    fn open(directory: &Path, bytes: usize, files: usize) -> io::Result<Self> {
        if !directory.is_absolute() || bytes < 256 || files < 2 {
            return Err(io::Error::other(
                "absolute log directory and positive limits required",
            ));
        }
        reject_links(directory)?;
        fs::create_dir_all(directory)?;
        let lease_path = directory.join("service-log.lock");
        reject_links(&lease_path)?;
        let lease = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lease_path)?;
        lease.try_lock().map_err(io::Error::other)?;
        validate_files(directory)?;
        let path = directory.join("service");
        let probe = OpenOptions::new().create(true).append(true).open(&path)?;
        let modified = probe.metadata()?.modified()?;
        drop(probe);
        // Do not re-date an ancient active file when resuming after a long stop.
        if modified.elapsed().unwrap_or_default() > MAX_AGE {
            fs::remove_file(&path)?;
        }
        let writer = checked(|| {
            let mut writer = FileRotate::new(
                &path,
                CountAndAge::new(files),
                ContentLimit::None,
                Compression::None,
                None,
            );
            // Apply age/count even on a quiet service's restart, not only on size roll.
            writer.rotate()?;
            Ok(writer)
        })?;
        Ok(Self {
            writer,
            directory: directory.to_path_buf(),
            rotated: SystemTime::now(),
            bytes,
            length: 0,
            _lease: lease,
        })
    }
    fn maintain(&mut self, now: SystemTime) -> io::Result<()> {
        validate_files(&self.directory)?;
        if now.duration_since(self.rotated).unwrap_or_default() >= DAY {
            checked(|| self.writer.rotate())?;
            self.rotated = now;
            self.length = 0;
        }
        Ok(())
    }
    fn write(&mut self, message: fmt::Arguments<'_>) -> io::Result<()> {
        self.maintain(SystemTime::now())?;
        checked(|| {
            // Stream formatted strings without an unbounded allocation. Preserve
            // UTF-8 boundaries (the crate's exact byte limiter can split a codepoint).
            fmt::write(
                &mut Utf8Writer(self),
                format_args!(
                    "[unix:{}] {message}\n",
                    SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs()
                ),
            )
            .map_err(|_| io::Error::other("bounded log write failed"))?;
            self.writer.flush()
        })?;
        // file-rotate can suppress open failures; never report successful capture
        // when no current file was opened after a roll.
        if fs::metadata(self.directory.join("service"))?.len() == 0 {
            return Err(io::Error::other(
                "log writer did not persist the diagnostic",
            ));
        }
        Ok(())
    }
    fn write_text(&mut self, mut text: &str) -> io::Result<()> {
        while !text.is_empty() {
            let mut end = text.len().min(self.bytes - self.length);
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            if end == 0 {
                self.writer.rotate()?;
                self.length = 0;
                continue;
            }
            self.writer.write_all(&text.as_bytes()[..end])?;
            self.length += end;
            text = &text[end..];
        }
        Ok(())
    }
}

struct Utf8Writer<'a>(&'a mut ServiceLog);
impl fmt::Write for Utf8Writer<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.write_text(text).map_err(|_| fmt::Error)
    }
}

fn checked<T>(action: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(action)).map_err(|_| io::Error::other("log rotation failed"))?
}
fn reject_links(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                #[cfg(windows)]
                let linked = {
                    use std::os::windows::fs::MetadataExt;
                    metadata.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let linked = metadata.file_type().is_symlink();
                if linked {
                    return Err(io::Error::other(
                        "log paths cannot traverse links or junctions",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
fn validate_files(directory: &Path) -> io::Result<()> {
    reject_links(directory)?;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "service" || name.starts_with("service.") {
            reject_links(&entry.path())?;
            if !entry.file_type()?.is_file() {
                return Err(io::Error::other("managed log path is not a regular file"));
            }
        }
    }
    Ok(())
}

pub struct LogGuard;
impl Drop for LogGuard {
    fn drop(&mut self) {
        if let Ok(mut log) = LOG.lock() {
            *log = None;
        }
    }
}
pub fn start_from_environment() -> io::Result<LogGuard> {
    if let Some(directory) = std::env::var_os("AINBOX_LOG_DIRECTORY") {
        let log = ServiceLog::open(Path::new(&directory), FILE_BYTES, FILES)?;
        *LOG.lock()
            .map_err(|_| io::Error::other("log state unavailable"))? = Some(log);
        diagnostic(format_args!(
            "AInbox: bounded service logging enabled (50 MiB x10, age14days)"
        ));
    }
    Ok(LogGuard)
}
pub fn diagnostic(message: fmt::Arguments<'_>) {
    if let Ok(mut log) = LOG.lock()
        && let Some(writer) = log.as_mut()
        && writer.write(message).is_err()
    {
        *log = None;
        eprintln!(
            "AInbox: bounded file logging failed; check log directory permissions/free space and restart. Diagnostics remain on stderr; no unbounded file fallback."
        );
    }
    eprintln!("{message}");
}
pub fn maintain() {
    if let Ok(mut log) = LOG.lock()
        && let Some(writer) = log.as_mut()
        && writer.maintain(SystemTime::now()).is_err()
    {
        *log = None;
        eprintln!(
            "AInbox: log retention failed; check directory permissions/free space and restart."
        );
    }
}

#[macro_export]
macro_rules! service_diagnostic {
    ($($arg:tt)*) => { $crate::service::logging::diagnostic(format_args!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "ainbox-log-test-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn files(&self) -> Vec<PathBuf> {
            fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| {
                    let name = p.file_name().unwrap().to_string_lossy();
                    name == "service" || name.starts_with("service.")
                })
                .collect()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn rotation_bounds_utf8_count_restart_and_unrelated_data() {
        let fixture = Fixture::new();
        let sentinel = fixture.0.join("ainbox.db");
        fs::write(&sentinel, "unchanged").unwrap();
        {
            let mut log = ServiceLog::open(&fixture.0, 256, 3).unwrap();
            for i in 0..100 {
                log.write(format_args!("русская диагностика {i} {}", "я".repeat(300)))
                    .unwrap();
            }
            log.write(format_args!("latest marker")).unwrap();
        }
        assert!(fixture.files().len() <= 3);
        for path in fixture.files() {
            assert!(fs::metadata(&path).unwrap().len() <= 256);
            fs::read_to_string(path).unwrap();
        }
        assert!(
            fixture
                .files()
                .iter()
                .any(|p| fs::read_to_string(p).unwrap().contains("latest marker"))
        );
        {
            let mut log = ServiceLog::open(&fixture.0, 256, 3).unwrap();
            log.write(format_args!("restart marker")).unwrap();
        }
        assert!(fixture.files().len() <= 3);
        assert_eq!(fs::read_to_string(sentinel).unwrap(), "unchanged");
    }
    #[test]
    fn startup_removes_old_owned_archives_even_below_count_limit() {
        let fixture = Fixture::new();
        let old = fixture.0.join("service.20000101T010000");
        let unrelated = fixture.0.join("other.20000101T010000");
        fs::write(&old, "old log").unwrap();
        fs::write(&unrelated, "keep").unwrap();
        let _log = ServiceLog::open(&fixture.0, 256, 10).unwrap();
        assert!(!old.exists());
        assert!(unrelated.exists());
    }
    #[test]
    fn idle_maintenance_rotates_and_prunes() {
        let fixture = Fixture::new();
        let mut log = ServiceLog::open(&fixture.0, 256, 3).unwrap();
        log.write(format_args!("day one")).unwrap();
        let before = log.writer.log_paths().len();
        log.maintain(SystemTime::now() + DAY).unwrap();
        assert!(log.writer.log_paths().len() > before);
    }
    #[test]
    fn old_active_file_is_not_redated_as_fresh_history() {
        let fixture = Fixture::new();
        let path = fixture.0.join("service");
        fs::write(&path, "ancient active log").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(SystemTime::now() - MAX_AGE - DAY))
            .unwrap();
        let _log = ServiceLog::open(&fixture.0, 256, 3).unwrap();
        assert!(fixture.files().iter().all(|p| {
            !fs::read_to_string(p)
                .unwrap()
                .contains("ancient active log")
        }));
    }
    #[test]
    fn second_writer_and_invalid_directory_are_rejected() {
        let fixture = Fixture::new();
        let _log = ServiceLog::open(&fixture.0, 256, 3).unwrap();
        assert!(ServiceLog::open(&fixture.0, 256, 3).is_err());
        let blocked = fixture.0.join("not-directory");
        fs::write(&blocked, "keep").unwrap();
        assert!(ServiceLog::open(&blocked, 256, 3).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn windows_rotation_reports_locked_file_instead_of_growing_without_limit() {
        use std::os::windows::fs::OpenOptionsExt;
        let fixture = Fixture::new();
        let mut log = ServiceLog::open(&fixture.0, 256, 3).unwrap();
        let _reader = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(fixture.0.join("service"))
            .unwrap();
        assert!(log.write(format_args!("{}", "x".repeat(1024))).is_err());
        assert!(fs::metadata(fixture.0.join("service")).unwrap().len() <= 256);
    }
}
