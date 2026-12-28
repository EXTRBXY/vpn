//! Выделенный каталог сессии, только имена из плана службы. ACL родителя — ответственность хоста.
use super::{Program, RuntimeError};
use crate::config::ConfigPlan;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

fn is_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(super) fn validate_dir(path: &Path) -> Result<(), RuntimeError> {
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(RuntimeError::UnsafeDirectory);
    }
    for component in path.ancestors() {
        let m = fs::symlink_metadata(component).map_err(|_| RuntimeError::UnsafeDirectory)?;
        if !m.is_dir() || is_reparse(&m) {
            return Err(RuntimeError::UnsafeDirectory);
        }
    }
    Ok(())
}

pub(super) struct SessionFiles {
    dir: PathBuf,
    created: Vec<PathBuf>,
}

impl SessionFiles {
    pub fn create(dir: PathBuf) -> Result<Self, RuntimeError> {
        validate_dir(dir.parent().ok_or(RuntimeError::UnsafeDirectory)?)?;
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder
            .create(&dir)
            .map_err(|_| RuntimeError::WriteConfig)?;
        Ok(Self {
            dir,
            created: vec![],
        })
    }
    pub fn config(&self, p: Program) -> PathBuf {
        self.dir.join(match p {
            Program::SingBox => "sing-box.json",
            Program::Xray => "xray.json",
        })
    }
    fn write(&mut self, path: PathBuf, bytes: &[u8]) -> Result<(), RuntimeError> {
        validate_dir(&self.dir)?;
        if path.parent() != Some(&self.dir) {
            return Err(RuntimeError::UnsafeDirectory);
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(0);
        }
        let mut file = opts.open(&path).map_err(|_| RuntimeError::WriteConfig)?;
        self.created.push(path);
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| RuntimeError::WriteConfig)
    }
    pub fn write_plan(&mut self, plan: ConfigPlan) -> Result<(), RuntimeError> {
        for rule in plan.rule_sets {
            self.write(rule.path, &rule.content)?;
        }
        let data = serde_json::to_vec(&plan.sing_box).map_err(|_| RuntimeError::WriteConfig)?;
        self.write(self.config(Program::SingBox), &data)?;
        if let Some(x) = plan.xray {
            let data = serde_json::to_vec(&x).map_err(|_| RuntimeError::WriteConfig)?;
            self.write(self.config(Program::Xray), &data)?;
        }
        Ok(())
    }
    pub fn cleanup(&mut self) -> Result<(), RuntimeError> {
        match fs::symlink_metadata(&self.dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.created.clear();
                return Ok(());
            }
            _ => validate_dir(&self.dir).map_err(|_| RuntimeError::Cleanup)?,
        }
        self.created.retain(|p| match fs::remove_file(p) {
            Ok(()) => false,
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        });
        if !self.created.is_empty() {
            return Err(RuntimeError::Cleanup);
        }
        match fs::remove_dir(&self.dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(RuntimeError::Cleanup),
        }
    }
}
