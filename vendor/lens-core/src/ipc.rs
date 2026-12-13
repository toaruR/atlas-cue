//! IPC layer, read side (architecture-v5 section 8). No Tauri types: the shell adapts these functions.

use crate::aggregator::Aggregator;
use crate::consts::{SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX};
use crate::knowledge::{KnowledgeKind, KnowledgeRecord, KnowledgeSuppressed};
use crate::knowledge_extract::{filter_candidate, CandidateEvidence, KnowledgeCandidate};
use crate::knowledge_service::{KnowledgeQuery, KnowledgeService, KnowledgeServiceError};
use crate::knowledge_store::{KnowledgeFs, KNOWLEDGE_SAVE_FAILED};
use crate::model::v5::{
    Detail, Ev, IpcError, IpcErrorCode, Origin, OriginKind, ProjectActivity, SourceHealth,
    UnifiedSession,
};
use crate::redact::{sanitize, Field};
use crate::settings::{SettingsFs, SettingsStore};
use serde::{Deserialize, Serialize};

/// Aggregator lifecycle as seen by the IPC layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Aggregator not started yet.
    NotStarted,
    /// First scan still running.
    FirstScan,
    /// First scan finished.
    Ready,
}

/// Read-only state behind the IPC read commands. Tests inject a fake.
pub trait IpcRead {
    fn phase(&self) -> Phase;
    fn projects(&self) -> Vec<ProjectActivity>;
    fn detail(&self, key: &str) -> Option<Detail>;
    fn health(&self) -> Vec<SourceHealth>;

    /// Looks up a session without asking callers to infer membership from transcript data.
    /// Fakes can rely on the project-detail fallback; the real aggregator overrides it.
    fn session(&self, uid: &str) -> Option<UnifiedSession> {
        self.projects()
            .into_iter()
            .find_map(|project| self.detail(&project.key))
            .and_then(|detail| detail.sessions.into_iter().find(|s| s.session_uid == uid))
    }
}

/// `IpcRead` over a real `Aggregator` plus externally tracked phase and source health.
pub struct AggregatorView<'a> {
    pub aggregator: &'a Aggregator,
    pub phase: Phase,
    pub health: Vec<SourceHealth>,
}

impl IpcRead for AggregatorView<'_> {
    fn phase(&self) -> Phase {
        self.phase
    }
    fn projects(&self) -> Vec<ProjectActivity> {
        self.aggregator.list_projects()
    }
    fn detail(&self, key: &str) -> Option<Detail> {
        self.aggregator.project_detail(key)
    }
    fn health(&self) -> Vec<SourceHealth> {
        self.health.clone()
    }
    fn session(&self, uid: &str) -> Option<UnifiedSession> {
        self.aggregator.session(uid)
    }
}

fn err(code: IpcErrorCode, message: &str) -> IpcError {
    IpcError {
        code,
        message: message.to_string(),
    }
}

/// `not_ready` while the first scan runs (or before start); otherwise rows ordered by lastUpdatedAt desc.
pub fn list_projects(s: &dyn IpcRead) -> Result<Vec<ProjectActivity>, IpcError> {
    if s.phase() != Phase::Ready {
        return Err(err(IpcErrorCode::NotReady, "first scan in progress"));
    }
    Ok(s.projects())
}

/// `invalid_argument` for an empty key, `project_not_found` for an unknown key.
pub fn get_project_detail(s: &dyn IpcRead, key: &str) -> Result<Detail, IpcError> {
    if key.is_empty() {
        return Err(err(IpcErrorCode::InvalidArgument, "key must not be empty"));
    }
    s.detail(key)
        .map(sanitize_detail)
        .ok_or_else(|| err(IpcErrorCode::ProjectNotFound, "project not found"))
}

/// `not_ready` only before the Aggregator has started; partial results during the first scan.
pub fn get_health(s: &dyn IpcRead) -> Result<Vec<SourceHealth>, IpcError> {
    if s.phase() == Phase::NotStarted {
        return Err(err(IpcErrorCode::NotReady, "aggregator not started"));
    }
    Ok(s.health())
}

// ---- write side ----

/// Filesystem check behind `set_source_root`. Injected so tests never touch the disk.
pub trait PathProbe {
    /// True when `path` can be read as a directory for a source of this origin.
    fn is_readable(&self, origin: &Origin, path: &str) -> bool;
}

/// Real probe: Windows paths via `read_dir`; WSL paths cannot be probed from the host
/// (the helper reports `root_unreadable`), so they pass.
pub struct RealPathProbe;

impl PathProbe for RealPathProbe {
    fn is_readable(&self, origin: &Origin, path: &str) -> bool {
        match origin.kind {
            OriginKind::Windows => std::fs::read_dir(path).is_ok(),
            OriginKind::Wsl => true,
        }
    }
}

/// `invalid_argument` for an empty distro, `distro_not_found` when not in `known_distros`,
/// `settings_save_failed` when the write fails.
pub fn set_distro_enabled<F: SettingsFs>(
    store: &mut SettingsStore<F>,
    known_distros: &[String],
    distro: &str,
    enabled: bool,
) -> Result<(), IpcError> {
    if distro.is_empty() {
        return Err(err(
            IpcErrorCode::InvalidArgument,
            "distro must not be empty",
        ));
    }
    if !known_distros.iter().any(|d| d == distro) {
        return Err(err(IpcErrorCode::DistroNotFound, "distro not found"));
    }
    store.set_distro_enabled(distro, enabled).map_err(|_| {
        err(
            IpcErrorCode::SettingsSaveFailed,
            "settings could not be saved",
        )
    })
}

fn is_drive_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == 92 || b[2] == b'/')
}

fn source_origin(source_id: &str) -> Origin {
    match source_id
        .strip_prefix("wsl:")
        .and_then(|r| r.rsplit_once(':'))
    {
        Some((distro, _)) => Origin {
            kind: OriginKind::Wsl,
            distro: Some(distro.to_string()),
        },
        None => Origin {
            kind: OriginKind::Windows,
            distro: None,
        },
    }
}

/// `source_not_found` when `source_id` is not in `known_sources`; `path_invalid` unless the path
/// is drive-absolute (Windows) or starts with `/` (WSL), and for UNC or unreadable paths;
/// `None` resets to the default. `settings_save_failed` when the write fails.
pub fn set_source_root<F: SettingsFs>(
    store: &mut SettingsStore<F>,
    known_sources: &[String],
    probe: &dyn PathProbe,
    source_id: &str,
    path: Option<&str>,
) -> Result<(), IpcError> {
    if source_id.is_empty() {
        return Err(err(
            IpcErrorCode::InvalidArgument,
            "sourceId must not be empty",
        ));
    }
    if !known_sources.iter().any(|s| s == source_id) {
        return Err(err(IpcErrorCode::SourceNotFound, "source not found"));
    }
    if let Some(p) = path {
        let origin = source_origin(source_id);
        let shape_ok = match origin.kind {
            OriginKind::Windows => is_drive_absolute(p),
            OriginKind::Wsl => p.starts_with('/'),
        };
        if !shape_ok || !probe.is_readable(&origin, p) {
            return Err(err(IpcErrorCode::PathInvalid, "path is not valid"));
        }
    }
    store.set_source_root(source_id, path).map_err(|_| {
        err(
            IpcErrorCode::SettingsSaveFailed,
            "settings could not be saved",
        )
    })
}

// ---- project knowledge (T006; intentionally independent from Tauri registration) ----

/// Fixed, content-free error codes for the three project-knowledge commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeIpcErrorCode {
    InvalidArgument,
    ProjectNotFound,
    SessionNotFound,
    KnowledgeNotFound,
    KnowledgeStoreUnavailable,
    KnowledgeSaveFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeIpcError {
    pub code: KnowledgeIpcErrorCode,
    pub message: &'static str,
}

fn knowledge_err(code: KnowledgeIpcErrorCode) -> KnowledgeIpcError {
    let message = match code {
        KnowledgeIpcErrorCode::InvalidArgument => "knowledge request is invalid",
        KnowledgeIpcErrorCode::ProjectNotFound => "project was not found",
        KnowledgeIpcErrorCode::SessionNotFound => "session was not found",
        KnowledgeIpcErrorCode::KnowledgeNotFound => "knowledge was not found",
        KnowledgeIpcErrorCode::KnowledgeStoreUnavailable => "knowledge store is unavailable",
        KnowledgeIpcErrorCode::KnowledgeSaveFailed => "knowledge could not be saved",
    };
    KnowledgeIpcError { code, message }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeEvidencePayload {
    pub source: String,
    pub excerpt: String,
    pub observed_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeRecordPayload {
    pub knowledge_id: String,
    pub project_key: String,
    pub claim: String,
    pub kind: KnowledgeKind,
    pub confidence: f64,
    pub state: crate::knowledge::KnowledgeState,
    pub verified_at: String,
    pub revision: u64,
    pub evidence: Vec<KnowledgeEvidencePayload>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeQueryPayload {
    pub items: Vec<KnowledgeRecordPayload>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeContextPayload {
    pub items: Vec<KnowledgeRecordPayload>,
    pub project_key: Option<String>,
    pub suppressed: Option<KnowledgeSuppressed>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionEvidenceInput {
    pub session_uid: String,
    pub source: String,
    pub locator: String,
    pub excerpt: String,
    pub observed_at: String,
}

fn is_store_disabled<F: KnowledgeFs>(service: &KnowledgeService<F>) -> bool {
    service.store().is_disabled()
}

fn project_is_known(read: &dyn IpcRead, project_key: &str) -> bool {
    read.projects().iter().any(|project| project.key == project_key)
}

fn service_error(error: KnowledgeServiceError) -> KnowledgeIpcError {
    match error {
        KnowledgeServiceError::InvalidArgument => knowledge_err(KnowledgeIpcErrorCode::InvalidArgument),
        KnowledgeServiceError::NotFound => knowledge_err(KnowledgeIpcErrorCode::KnowledgeNotFound),
        KnowledgeServiceError::Store(error) if error.code == KNOWLEDGE_SAVE_FAILED => {
            knowledge_err(KnowledgeIpcErrorCode::KnowledgeSaveFailed)
        }
        KnowledgeServiceError::Store(_) => knowledge_err(KnowledgeIpcErrorCode::KnowledgeStoreUnavailable),
    }
}

fn payload(record: &KnowledgeRecord) -> KnowledgeRecordPayload {
    KnowledgeRecordPayload {
        knowledge_id: record.knowledge_id.clone(),
        project_key: sanitize(&record.project_key, Field::Text),
        claim: sanitize(&record.claim, Field::Text),
        kind: record.kind,
        confidence: record.confidence,
        state: record.state,
        verified_at: record.verified_at.clone(),
        revision: record.revision,
        evidence: record
            .evidence
            .iter()
            .map(|e| KnowledgeEvidencePayload {
                source: sanitize(&e.source, Field::Text),
                excerpt: sanitize(&e.excerpt, Field::Text),
                observed_at: e.observed_at.clone(),
            })
            .collect(),
    }
}

/// Contract behind `get_project_knowledge`; its DTO serializes to camelCase.
pub fn get_project_knowledge<F: KnowledgeFs>(
    read: &dyn IpcRead,
    service: &KnowledgeService<F>,
    project_key: &str,
    query: Option<&str>,
    limit: Option<usize>,
    include_stale: bool,
) -> Result<KnowledgeQueryPayload, KnowledgeIpcError> {
    if is_store_disabled(service) {
        return Err(knowledge_err(KnowledgeIpcErrorCode::KnowledgeStoreUnavailable));
    }
    if project_key.trim().is_empty() {
        return Err(knowledge_err(KnowledgeIpcErrorCode::InvalidArgument));
    }
    if !project_is_known(read, project_key) {
        return Err(knowledge_err(KnowledgeIpcErrorCode::ProjectNotFound));
    }
    let requested_limit = limit.unwrap_or(SEARCH_LIMIT_DEFAULT);
    if !(1..=SEARCH_LIMIT_MAX).contains(&requested_limit) {
        return Err(knowledge_err(KnowledgeIpcErrorCode::InvalidArgument));
    }
    // Fetch the command maximum first so `truncated` is exact for every smaller legal limit.
    let result = service
        .query(KnowledgeQuery {
            project_key: project_key.to_owned(),
            query: query.map(str::to_owned),
            limit: Some(SEARCH_LIMIT_MAX),
            include_stale,
        })
        .map_err(service_error)?;
    let truncated = result.records.len() > requested_limit;
    Ok(KnowledgeQueryPayload {
        items: result.records.into_iter().take(requested_limit).map(|r| payload(&r)).collect(),
        truncated,
    })
}

/// Contract behind `get_session_knowledge_context`; a session never supplies a caller-selected key.
pub fn get_session_knowledge_context<F: KnowledgeFs>(
    read: &dyn IpcRead,
    service: &KnowledgeService<F>,
    session_uid: &str,
) -> Result<KnowledgeContextPayload, KnowledgeIpcError> {
    if is_store_disabled(service) {
        return Err(knowledge_err(KnowledgeIpcErrorCode::KnowledgeStoreUnavailable));
    }
    if session_uid.trim().is_empty() {
        return Err(knowledge_err(KnowledgeIpcErrorCode::InvalidArgument));
    }
    let session = read
        .session(session_uid)
        .ok_or_else(|| knowledge_err(KnowledgeIpcErrorCode::SessionNotFound))?;
    let Some(project) = session.projects.first() else {
        return Ok(KnowledgeContextPayload {
            items: Vec::new(),
            project_key: None,
            suppressed: Some(KnowledgeSuppressed::NoProject),
            truncated: false,
        });
    };
    if session.health.completeness != crate::model::Completeness::Complete {
        return Ok(KnowledgeContextPayload {
            items: Vec::new(),
            project_key: Some(project.key.clone()),
            suppressed: Some(KnowledgeSuppressed::SourcePartial),
            truncated: false,
        });
    }
    let context = service.context(&project.key).map_err(service_error)?;
    Ok(KnowledgeContextPayload {
        items: context.records.iter().map(payload).collect(),
        project_key: Some(project.key.clone()),
        suppressed: context.suppressed,
        truncated: context.truncated,
    })
}

/// Contract behind `correct_knowledge`.  Evidence is accepted only from known sessions of the
/// predecessor's exact project, before the store mutation starts.
pub fn correct_knowledge<F: KnowledgeFs>(
    read: &dyn IpcRead,
    service: &mut KnowledgeService<F>,
    knowledge_id: &str,
    replacement_claim: &str,
    kind: KnowledgeKind,
    evidence: Vec<CorrectionEvidenceInput>,
) -> Result<KnowledgeRecordPayload, KnowledgeIpcError> {
    if is_store_disabled(service) {
        return Err(knowledge_err(KnowledgeIpcErrorCode::KnowledgeStoreUnavailable));
    }
    if knowledge_id.trim().is_empty()
        || replacement_claim.trim().is_empty()
        || !(1..=3).contains(&evidence.len())
    {
        return Err(knowledge_err(KnowledgeIpcErrorCode::InvalidArgument));
    }
    let Some(predecessor) = service
        .store()
        .snapshot()
        .records
        .iter()
        .find(|record| record.knowledge_id == knowledge_id)
    else {
        return Err(knowledge_err(KnowledgeIpcErrorCode::KnowledgeNotFound));
    };
    if predecessor.state != crate::knowledge::KnowledgeState::Active
        || evidence.iter().any(|item| {
            read.session(&item.session_uid).is_none_or(|session| {
                !session.projects.iter().any(|project| project.key == predecessor.project_key)
            })
        })
    {
        return Err(knowledge_err(KnowledgeIpcErrorCode::InvalidArgument));
    }
    let candidate = filter_candidate(
        KnowledgeCandidate {
            claim: replacement_claim.to_owned(),
            kind,
            confidence: 1.0,
            evidence: evidence
                .into_iter()
                .map(|item| CandidateEvidence {
                    session_uid: item.session_uid,
                    source: item.source,
                    locator: item.locator,
                    excerpt: item.excerpt,
                    observed_at: item.observed_at,
                })
                .collect(),
        },
        true,
    )
    .map_err(|_| knowledge_err(KnowledgeIpcErrorCode::InvalidArgument))?;
    service.correct(knowledge_id, candidate).map(|record| payload(&record)).map_err(service_error)
}

// ---- events and sanitization ----

fn sanitize_session(mut s: UnifiedSession) -> UnifiedSession {
    let t = &mut s.current_task;
    for f in [
        &mut t.title,
        &mut t.last_user_message,
        &mut t.last_assistant_message,
        &mut t.last_thinking,
    ] {
        if let Some(v) = f.as_mut() {
            *v = sanitize(v, Field::Text);
        }
    }
    if let Some(a) = t.active_tool.as_mut() {
        a.input = sanitize(&a.input, Field::Text);
    }
    s
}

/// Redacts and truncates every body field of a detail payload before it leaves the process.
pub fn sanitize_detail(mut d: Detail) -> Detail {
    d.sessions = d.sessions.into_iter().map(sanitize_session).collect();
    d
}

/// `projects_changed` event.
pub fn ev_projects_changed(
    upserts: Vec<ProjectActivity>,
    removes: Vec<String>,
    order: Vec<String>,
) -> Ev {
    Ev::ProjectsChanged {
        upserts,
        removes,
        order,
    }
}

/// `project_detail_changed` event.
pub fn ev_project_detail_changed(key: &str) -> Ev {
    Ev::ProjectDetailChanged {
        key: key.to_string(),
    }
}

/// `health_changed` event.
pub fn ev_health_changed(sources: Vec<SourceHealth>) -> Ev {
    Ev::HealthChanged { sources }
}
