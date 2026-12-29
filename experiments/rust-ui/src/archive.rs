//! Общий с WPF архив. Файлами журнала владеет один фоновый поток.
use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const MARKER: &str = "persistent-logging.enabled";
const MAX_BYTES: u64 = 1_000_000;
const FILES: usize = 5;
const CAPACITY: usize = 64;
const BOM: &[u8] = b"\xef\xbb\xbf";
const WRITE_ERROR: &str = "Ошибка записи архива. Проверьте доступ к папке журналов.";

pub struct Archive {
    pub directory: PathBuf,
    enabled: bool,
    queue: Sender<String>,
    done: Receiver<()>,
    error: Arc<Mutex<Option<&'static str>>>,
}

impl Archive {
    pub fn open(directory: PathBuf) -> io::Result<Self> {
        let enabled = directory.join(MARKER).is_file();
        let (queue, rows) = bounded::<String>(CAPACITY);
        let (finished, done) = bounded(1);
        let error = Arc::new(Mutex::new(None));
        let status = error.clone();
        let root = directory.clone();
        std::thread::Builder::new()
            .name("log-archive".into())
            .spawn(move || {
                for row in rows {
                    let failed = write_row(&root, row.as_bytes()).is_err();
                    *status.lock().unwrap() = failed.then_some(WRITE_ERROR);
                }
                let _ = finished.send(());
            })?;
        Ok(Self {
            directory,
            enabled,
            queue,
            done,
            error,
        })
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn error(&self) -> Option<&'static str> {
        *self.error.lock().unwrap()
    }

    pub fn toggle(&mut self) {
        let marker = self.directory.join(MARKER);
        let result = if self.enabled {
            match fs::remove_file(marker) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        } else {
            fs::create_dir_all(&self.directory).and_then(|_| fs::write(marker, "enabled"))
        };
        let mut error = self.error.lock().unwrap();
        if result.is_ok() {
            self.enabled = !self.enabled;
            *error = None;
        } else {
            *error = Some("Не удалось изменить настройку архива.");
        }
    }

    pub fn append(&self, time: DateTime<Utc>, level: &str, source: &str, safe: &str) {
        if !self.enabled {
            return;
        }
        let line = format!(
            "[{}.{:07}+00:00] [{}] [{source}] {safe}\r\n",
            time.format("%Y-%m-%dT%H:%M:%S"),
            time.timestamp_subsec_nanos() / 100,
            level.to_ascii_uppercase()
        );
        if self
            .queue
            .send_timeout(line, Duration::from_secs(2))
            .is_err()
        {
            *self.error.lock().unwrap() =
                Some("Архив не успевает записывать журнал. Строка пропущена.");
        }
    }

    pub fn finish(self) {
        drop(self.queue);
        let _ = self.done.recv_timeout(Duration::from_secs(5));
    }
}

fn path(root: &Path, index: usize) -> PathBuf {
    if index == 0 {
        root.join("developer.log")
    } else {
        root.join(format!("developer.{index}.log"))
    }
}

fn write_row(root: &Path, row: &[u8]) -> io::Result<()> {
    let current = path(root, 0);
    let len = match fs::metadata(&current) {
        Ok(info) => info.len(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e),
    };
    if len + row.len() as u64 > MAX_BYTES {
        for i in (1..FILES).rev() {
            let from = path(root, i - 1);
            if from.try_exists()? {
                fs::rename(from, path(root, i))?;
            }
        }
    }
    let mut file = OpenOptions::new().create(true).append(true).open(current)?;
    if file.metadata()?.len() == 0 {
        file.write_all(BOM)?;
    }
    file.write_all(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        std::env::temp_dir().join(format!("NothingVpn.archive.{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn shares_wpf_marker_bom_and_timestamps_without_deleting_history() {
        let dir = root();
        let time = DateTime::parse_from_rfc3339("2026-11-20T08:05:18.1234567+02:00")
            .unwrap()
            .to_utc();
        let mut archive = Archive::open(dir.clone()).unwrap();
        archive.append(time, "info", "app", "before");
        assert!(!dir.exists());
        archive.toggle();
        archive.append(time, "warn", "sing-box", "first");
        archive.finish();
        assert_eq!(fs::read_to_string(dir.join(MARKER)).unwrap(), "enabled");
        let mut archive = Archive::open(dir.clone()).unwrap();
        assert!(archive.enabled());
        archive.append(time, "info", "app", "second");
        archive.toggle();
        archive.append(time, "info", "app", "disabled");
        archive.finish();
        assert!(!dir.join(MARKER).exists());
        let text = fs::read_to_string(path(&dir, 0)).unwrap();
        assert_eq!(
            text,
            "\u{feff}[2026-11-20T06:05:18.1234567+00:00] [WARN] [sing-box] first\r\n[2026-11-20T06:05:18.1234567+00:00] [INFO] [app] second\r\n"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rotates_by_utf8_bytes_and_drains_on_shutdown() {
        let dir = root();
        let mut archive = Archive::open(dir.clone()).unwrap();
        archive.toggle();
        for i in 0..40 {
            archive.append(
                DateTime::UNIX_EPOCH,
                "info",
                "app",
                &format!("#{i} {}", "я".repeat(90_000)),
            );
        }
        archive.finish();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), FILES + 1);
        for i in 0..FILES {
            let text = fs::read_to_string(path(&dir, i)).unwrap();
            assert!(text.len() <= MAX_BYTES as usize);
            assert!(text.contains(&format!("#{} ", 39 - i * 5)));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reports_write_failure_and_preserves_marker_on_failed_toggle() {
        let dir = root();
        fs::create_dir_all(dir.join(MARKER)).unwrap();
        let mut archive = Archive::open(dir.clone()).unwrap();
        archive.toggle();
        assert!(!archive.enabled() && archive.error().is_some());
        fs::remove_dir(dir.join(MARKER)).unwrap();
        fs::create_dir(path(&dir, 0)).unwrap();
        archive.toggle();
        let status = archive.error.clone();
        archive.append(DateTime::UNIX_EPOCH, "error", "app", "test");
        archive.finish();
        assert_eq!(*status.lock().unwrap(), Some(WRITE_ERROR));
        fs::remove_dir_all(dir).unwrap();
    }
}
