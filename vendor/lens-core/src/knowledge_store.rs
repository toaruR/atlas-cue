//! Durable, fail-closed storage for project knowledge.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    clock::Clock,
    consts::KNOWLEDGE_SCHEMA_VERSION,
    knowledge::{KnowledgeRecord, KnowledgeState},
    model::Diagnostic,
};

pub const KNOWLEDGE_FILE: &str = "knowledge-v1.json";
pub const KNOWLEDGE_TMP_FILE: &str = "knowledge-v1.json.tmp";
pub const KNOWLEDGE_BAD_FILE: &str = "knowledge-v1.json.bad";
pub const KNOWLEDGE_SAVE_FAILED: &str = "knowledge_save_failed";
pub const KNOWLEDGE_STORE_CORRUPT: &str = "knowledge_store_corrupt";
pub const KNOWLEDGE_STORE_UNAVAILABLE: &str = "knowledge_store_unavailable";
pub const KNOWLEDGE_QUARANTINE_FAILED: &str = "knowledge_quarantine_failed";

const STALE_AFTER: Duration = Duration::from_secs(180 * 24 * 60 * 60);
const PURGE_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// File operations are injectable so every failure boundary is testable.
pub trait KnowledgeFs {
    fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>>;
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    fn write(&self, path: &Path, data: &[u8]) -> io::Result<()>;
    fn set_private(&self, path: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RealKnowledgeFs;

impl KnowledgeFs for RealKnowledgeFs {
    fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        fs::write(path, data)
    }

    fn set_private(&self, path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        }
        #[cfg(not(unix))]
        {
            // The per-user application-data directory supplies the Windows ACL. Keep this
            // explicit operation injectable; Windows integration may validate it at startup.
            let _ = path;
            Ok(())
        }
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeSnapshot {
    pub version: u32,
    #[serde(default)]
    pub records: Vec<KnowledgeRecord>,
    /// Reserved durable extraction watermarks; later stages own their shape.
    #[serde(default)]
    pub watermarks: BTreeMap<String, serde_json::Value>,
}

impl Default for KnowledgeSnapshot {
    fn default() -> Self {
        Self {
            version: KNOWLEDGE_SCHEMA_VERSION,
            records: Vec::new(),
            watermarks: BTreeMap::new(),
        }
    }
}

impl KnowledgeSnapshot {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut snapshot: Self = serde_json::from_slice(bytes).ok()?;
        snapshot.validate().ok()?;
        Some(snapshot)
    }

    fn validate(&mut self) -> Result<(), ()> {
        if self.version != KNOWLEDGE_SCHEMA_VERSION {
            return Err(());
        }
        for record in &mut self.records {
            record.validate().map_err(|_| ())?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnowledgeStoreError {
    pub code: &'static str,
}

/// Single-file store. A disabled store never overwrites a possibly recoverable file.
pub struct KnowledgeStore<F: KnowledgeFs = RealKnowledgeFs> {
    fs: F,
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    snapshot: KnowledgeSnapshot,
    disabled: bool,
    diagnostics: Vec<Diagnostic>,
}

impl<F: KnowledgeFs> KnowledgeStore<F> {
    pub fn load(fs: F, dir: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> Self {
        let dir = dir.into();
        let path = dir.join(KNOWLEDGE_FILE);
        let mut store = Self {
            fs,
            dir,
            clock,
            snapshot: KnowledgeSnapshot::default(),
            disabled: false,
            diagnostics: Vec::new(),
        };
        match store.fs.read(&path) {
            Ok(None) => {}
            Ok(Some(bytes)) => match KnowledgeSnapshot::decode(&bytes) {
                Some(snapshot) => store.snapshot = snapshot,
                None => store.disable_corrupt(),
            },
            Err(_) => store.disable_corrupt(),
        }
        store
    }

    /// Reads the last committed snapshot without quarantining the file or saving lifecycle changes.
    pub fn load_read_only(fs: F, dir: PathBuf, clock: Arc<dyn Clock>) -> Option<Self> {
        let snapshot = KnowledgeSnapshot::decode(&fs.read(&dir.join(KNOWLEDGE_FILE)).ok()??)?;
        let mut store = Self {
            fs,
            dir,
            clock,
            snapshot,
            disabled: false,
            diagnostics: Vec::new(),
        };
        store.apply_lifecycle();
        Some(store)
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(KNOWLEDGE_FILE)
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn snapshot(&self) -> &KnowledgeSnapshot {
        &self.snapshot
    }

    /// Commits only after the full UTF-8 temporary file, privacy operation, and same-directory
    /// rename all succeed. Therefore callers retain the exact old in-memory snapshot on failure.
    pub fn replace_snapshot(
        &mut self,
        mut next: KnowledgeSnapshot,
    ) -> Result<(), KnowledgeStoreError> {
        if self.disabled {
            return Err(KnowledgeStoreError {
                code: KNOWLEDGE_STORE_UNAVAILABLE,
            });
        }
        if next.validate().is_err() || self.persist(&next).is_err() {
            self.disabled = true;
            self.push_diagnostic(KNOWLEDGE_SAVE_FAILED);
            return Err(KnowledgeStoreError {
                code: KNOWLEDGE_SAVE_FAILED,
            });
        }
        self.snapshot = next;
        Ok(())
    }

    pub fn save(&mut self) -> Result<(), KnowledgeStoreError> {
        self.replace_snapshot(self.snapshot.clone())
    }

    /// Applies the 180-day stale rule and 30-day physical-GC rule against the injected clock.
    /// This mutates memory only; callers use `save`/`replace_snapshot` to commit it atomically.
    pub fn apply_lifecycle(&mut self) -> usize {
        let now = self.clock.now();
        let before = self.snapshot.records.len();
        for record in &mut self.snapshot.records {
            if record.state == KnowledgeState::Active
                && elapsed_at_least(now, &record.verified_at, STALE_AFTER)
            {
                record.state = KnowledgeState::Stale;
            }
        }
        self.snapshot.records.retain(|record| {
            !matches!(
                record.state,
                KnowledgeState::Retracted | KnowledgeState::Expired
            ) || !elapsed_at_least(now, &record.updated_at, PURGE_AFTER)
        });
        before - self.snapshot.records.len()
    }

    fn persist(&self, snapshot: &KnowledgeSnapshot) -> io::Result<()> {
        self.fs.create_dir_all(&self.dir)?;
        let bytes = serde_json::to_vec(snapshot)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let tmp = self.dir.join(KNOWLEDGE_TMP_FILE);
        self.fs.write(&tmp, text.as_bytes())?;
        self.fs.set_private(&tmp)?;
        self.fs.rename(&tmp, &self.path())
    }

    fn disable_corrupt(&mut self) {
        self.disabled = true;
        self.push_diagnostic(KNOWLEDGE_STORE_CORRUPT);
        let path = self.path();
        let bad = self.dir.join(KNOWLEDGE_BAD_FILE);
        if self
            .fs
            .remove_file(&bad)
            .and_then(|()| self.fs.rename(&path, &bad))
            .is_err()
        {
            self.push_diagnostic(KNOWLEDGE_QUARANTINE_FAILED);
        }
    }

    fn push_diagnostic(&mut self, code: &str) {
        self.diagnostics.push(Diagnostic {
            code: code.to_string(),
            count: 1,
        });
    }
}

fn elapsed_at_least(now: SystemTime, timestamp: &str, threshold: Duration) -> bool {
    DateTime::parse_from_rfc3339(timestamp)
        .map(|time| {
            DateTime::<Utc>::from(now)
                >= time.with_timezone(&Utc)
                    + chrono::Duration::from_std(threshold).expect("fixed duration")
        })
        .unwrap_or(false)
}
