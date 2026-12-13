//! Transactional project-knowledge mutations and retrieval.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
    time::SystemTime,
};

use chrono::{DateTime, SecondsFormat, Utc};
use uuid::Uuid;

use crate::{
    clock::Clock,
    consts::{AUTO_PROVIDE_LIMIT, SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX},
    knowledge::{claim_key, normalize_text, KnowledgeEvidence, KnowledgeRecord, KnowledgeState},
    knowledge_extract::SafeKnowledgeCandidate,
    knowledge_store::{KnowledgeFs, KnowledgeStore, KnowledgeStoreError},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeQuery {
    pub project_key: String,
    pub query: Option<String>,
    pub limit: Option<usize>,
    pub include_stale: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KnowledgeQueryResult {
    pub records: Vec<KnowledgeRecord>,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KnowledgeContext {
    pub records: Vec<KnowledgeRecord>,
    pub truncated: bool,
    pub suppressed: Option<crate::knowledge::KnowledgeSuppressed>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnowledgeServiceError {
    InvalidArgument,
    NotFound,
    Store(KnowledgeStoreError),
}

/// Owns read-modify-write transactions so a correction is never half persisted.
pub struct KnowledgeService<F: KnowledgeFs> {
    store: KnowledgeStore<F>,
    clock: Arc<dyn Clock>,
}

impl<F: KnowledgeFs> KnowledgeService<F> {
    pub fn new(store: KnowledgeStore<F>, clock: Arc<dyn Clock>) -> Self {
        Self { store, clock }
    }

    pub fn store(&self) -> &KnowledgeStore<F> {
        &self.store
    }

    pub fn upsert(
        &mut self,
        project_key: &str,
        candidate: SafeKnowledgeCandidate,
    ) -> Result<KnowledgeRecord, KnowledgeServiceError> {
        if project_key.trim().is_empty() {
            return Err(KnowledgeServiceError::InvalidArgument);
        }
        let now = timestamp(self.clock.now());
        let key = claim_key(project_key, &candidate.claim);
        let mut next = self.store.snapshot().clone();
        if let Some(existing) = next.records.iter_mut().find(|record| {
            record.project_key == project_key
                && record.claim_key == key
                && matches!(record.state, KnowledgeState::Active | KnowledgeState::Stale)
        }) {
            merge_evidence(&mut existing.evidence, candidate.evidence);
            existing.confidence = existing.confidence.max(candidate.confidence);
            existing.verified_at = latest_timestamp(&existing.verified_at, &now);
            existing.updated_at = now;
            existing.revision += 1;
            let record = existing.clone();
            self.store
                .replace_snapshot(next)
                .map_err(KnowledgeServiceError::Store)?;
            return Ok(record);
        }
        let record = new_record(project_key, candidate, now, None);
        next.records.push(record.clone());
        self.store
            .replace_snapshot(next)
            .map_err(KnowledgeServiceError::Store)?;
        Ok(record)
    }

    pub fn correct(
        &mut self,
        knowledge_id: &str,
        replacement: SafeKnowledgeCandidate,
    ) -> Result<KnowledgeRecord, KnowledgeServiceError> {
        let now = timestamp(self.clock.now());
        let mut next = self.store.snapshot().clone();
        let Some(index) = next.records.iter().position(|record| {
            record.knowledge_id == knowledge_id && record.state == KnowledgeState::Active
        }) else {
            return Err(KnowledgeServiceError::NotFound);
        };
        let project_key = next.records[index].project_key.clone();
        if replacement
            .evidence
            .iter()
            .any(|e| e.session_uid.trim().is_empty())
        {
            return Err(KnowledgeServiceError::InvalidArgument);
        }
        let predecessor = &mut next.records[index];
        predecessor.state = KnowledgeState::Retracted;
        predecessor.reason = Some("corrected".to_owned());
        predecessor.updated_at = now.clone();
        predecessor.revision += 1;
        let successor = new_record(
            &project_key,
            replacement,
            now,
            Some(knowledge_id.to_owned()),
        );
        next.records.push(successor.clone());
        self.store
            .replace_snapshot(next)
            .map_err(KnowledgeServiceError::Store)?;
        Ok(successor)
    }

    pub fn query(
        &self,
        request: KnowledgeQuery,
    ) -> Result<KnowledgeQueryResult, KnowledgeServiceError> {
        if request.project_key.trim().is_empty() {
            return Err(KnowledgeServiceError::InvalidArgument);
        }
        let limit = request.limit.unwrap_or(SEARCH_LIMIT_DEFAULT);
        if !(1..=SEARCH_LIMIT_MAX).contains(&limit) {
            return Err(KnowledgeServiceError::InvalidArgument);
        }
        let normalized = request
            .query
            .as_deref()
            .map(normalize_text)
            .unwrap_or_default();
        if normalized.chars().count() > crate::consts::CLAIM_MAX_CHARS {
            return Err(KnowledgeServiceError::InvalidArgument);
        }
        let tokens: Vec<_> = normalized
            .split(' ')
            .filter(|token| !token.is_empty())
            .collect();
        let mut records = canonical(
            self.store.snapshot().records.iter(),
            &request.project_key,
            request.include_stale,
        )
        .into_iter()
        .filter(|record| {
            tokens
                .iter()
                .all(|token| record.normalized_claim.contains(token))
        })
        .cloned()
        .collect::<Vec<_>>();
        records.sort_by(|a, b| {
            b.confidence
                .total_cmp(&a.confidence)
                .then_with(|| b.verified_at.cmp(&a.verified_at))
                .then_with(|| a.knowledge_id.cmp(&b.knowledge_id))
        });
        records.truncate(limit);
        Ok(KnowledgeQueryResult { records, limit })
    }

    pub fn context(&self, project_key: &str) -> Result<KnowledgeContext, KnowledgeServiceError> {
        let query = self.query(KnowledgeQuery {
            project_key: project_key.to_owned(),
            query: None,
            limit: Some(SEARCH_LIMIT_MAX),
            include_stale: false,
        })?;
        let mut records = query.records;
        let truncated = records.len() > AUTO_PROVIDE_LIMIT;
        records.truncate(AUTO_PROVIDE_LIMIT);
        Ok(KnowledgeContext {
            suppressed: if records.is_empty() {
                Some(crate::knowledge::KnowledgeSuppressed::NoActiveKnowledge)
            } else {
                None
            },
            records,
            truncated,
        })
    }

    pub fn apply_lifecycle(&mut self) -> Result<usize, KnowledgeServiceError> {
        let count = self.store.apply_lifecycle();
        self.store.save().map_err(KnowledgeServiceError::Store)?;
        Ok(count)
    }
}

fn canonical<'a>(
    records: impl Iterator<Item = &'a KnowledgeRecord>,
    project_key: &str,
    include_stale: bool,
) -> Vec<&'a KnowledgeRecord> {
    let mut selected = BTreeMap::<&str, &KnowledgeRecord>::new();
    for record in records.filter(|record| {
        record.project_key == project_key
            && (record.state == KnowledgeState::Active
                || include_stale && record.state == KnowledgeState::Stale)
    }) {
        selected
            .entry(&record.claim_key)
            .and_modify(|current| {
                if record.confidence.total_cmp(&current.confidence).is_gt()
                    || (record.confidence == current.confidence
                        && (record.updated_at > current.updated_at
                            || (record.updated_at == current.updated_at
                                && record.knowledge_id < current.knowledge_id)))
                {
                    *current = record;
                }
            })
            .or_insert(record);
    }
    selected.into_values().collect()
}

fn merge_evidence(existing: &mut Vec<KnowledgeEvidence>, incoming: Vec<KnowledgeEvidence>) {
    let mut seen = existing.iter().map(evidence_key).collect::<HashSet<_>>();
    for evidence in incoming {
        if existing.len() == 3 {
            break;
        }
        if seen.insert(evidence_key(&evidence)) {
            existing.push(evidence);
        }
    }
}
fn evidence_key(e: &KnowledgeEvidence) -> (String, String, String) {
    (
        e.session_uid.clone(),
        e.locator.clone(),
        e.excerpt_sha256.clone(),
    )
}
fn latest_timestamp(current: &str, now: &str) -> String {
    if current > now {
        current.to_owned()
    } else {
        now.to_owned()
    }
}
fn timestamp(value: SystemTime) -> String {
    DateTime::<Utc>::from(value).to_rfc3339_opts(SecondsFormat::Secs, true)
}
fn new_id() -> String {
    Uuid::new_v4().to_string()
}
fn new_record(
    project_key: &str,
    candidate: SafeKnowledgeCandidate,
    now: String,
    supersedes: Option<String>,
) -> KnowledgeRecord {
    KnowledgeRecord {
        knowledge_id: new_id(),
        project_key: project_key.to_owned(),
        normalized_claim: normalize_text(&candidate.claim),
        claim_key: claim_key(project_key, &candidate.claim),
        claim: candidate.claim,
        kind: candidate.kind,
        confidence: candidate.confidence,
        state: KnowledgeState::Active,
        created_at: now.clone(),
        updated_at: now.clone(),
        verified_at: now,
        revision: 1,
        evidence: candidate.evidence,
        supersedes,
        reason: None,
    }
}
