//! Pure project-knowledge domain model and validation.

use crate::{
    consts::{
        CLAIM_MAX_CHARS, EVIDENCE_MAX_CHARS, KNOWLEDGE_KINDS, KNOWLEDGE_LOCATOR_PREFIXES,
        KNOWLEDGE_STATES, KNOWLEDGE_SUPPRESSED_REASONS,
    },
    redact::sanitize_knowledge_excerpt,
};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fmt};
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KnowledgeKind {
    Fact,
    Procedure,
    Decision,
    Warning,
}
impl KnowledgeKind {
    pub const ALL: [&'static str; 4] = KNOWLEDGE_KINDS;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KnowledgeState {
    Active,
    Stale,
    Retracted,
    Expired,
}
impl KnowledgeState {
    pub const ALL: [&'static str; 4] = KNOWLEDGE_STATES;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeSuppressed {
    NoProject,
    NoActiveKnowledge,
    SourcePartial,
    StoreDisabled,
}
impl KnowledgeSuppressed {
    pub const ALL: [&'static str; 4] = KNOWLEDGE_SUPPRESSED_REASONS;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locator {
    Line(u64),
    Step(u64),
}
impl Locator {
    pub fn parse(value: &str) -> Result<Self, KnowledgeValidationError> {
        let (prefix, number) = value
            .split_once(':')
            .ok_or(KnowledgeValidationError::InvalidLocator)?;
        let number = number
            .parse::<u64>()
            .map_err(|_| KnowledgeValidationError::InvalidLocator)?;
        if number == 0 {
            return Err(KnowledgeValidationError::InvalidLocator);
        }
        if prefix == KNOWLEDGE_LOCATOR_PREFIXES[0] {
            Ok(Self::Line(number))
        } else if prefix == KNOWLEDGE_LOCATOR_PREFIXES[1] {
            Ok(Self::Step(number))
        } else {
            Err(KnowledgeValidationError::InvalidLocator)
        }
    }
}
impl fmt::Display for Locator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Line(n) => write!(f, "line:{n}"),
            Self::Step(n) => write!(f, "step:{n}"),
        }
    }
}

/// NFC, trim, and collapse every whitespace run to one ASCII space.
pub fn normalize_text(value: &str) -> String {
    value
        .nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
/// Stable SHA-256 hexadecimal duplicate key.
pub fn claim_key(project_key: &str, claim: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(project_key.as_bytes());
    hash.update(b"\n");
    hash.update(normalize_text(claim).as_bytes());
    format!("{:x}", hash.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeEvidence {
    pub session_uid: String,
    pub source: String,
    pub locator: String,
    pub excerpt: String,
    pub excerpt_sha256: String,
    pub observed_at: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeRecord {
    pub knowledge_id: String,
    pub project_key: String,
    pub claim: String,
    pub normalized_claim: String,
    pub claim_key: String,
    pub kind: KnowledgeKind,
    pub confidence: f64,
    pub state: KnowledgeState,
    pub created_at: String,
    pub updated_at: String,
    pub verified_at: String,
    pub revision: u64,
    pub evidence: Vec<KnowledgeEvidence>,
    pub supersedes: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnowledgeValidationError {
    EmptyProjectKey,
    InvalidKnowledgeId,
    ClaimTooLong,
    EmptyClaim,
    InvalidClaimKey,
    InvalidConfidence,
    InvalidRevision,
    InvalidTimestamp,
    InvalidEvidenceCount,
    InvalidLocator,
    UnsafeExcerpt,
    InvalidExcerptHash,
}
impl fmt::Display for KnowledgeValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for KnowledgeValidationError {}

impl KnowledgeRecord {
    /// Normalizes record text/evidence then verifies every persistence invariant.
    pub fn validate(&mut self) -> Result<(), KnowledgeValidationError> {
        if self.project_key.trim().is_empty() {
            return Err(KnowledgeValidationError::EmptyProjectKey);
        }
        if !is_uuid_v4(&self.knowledge_id) {
            return Err(KnowledgeValidationError::InvalidKnowledgeId);
        }
        if self.claim.chars().count() > CLAIM_MAX_CHARS {
            return Err(KnowledgeValidationError::ClaimTooLong);
        }
        self.normalized_claim = normalize_text(&self.claim);
        if self.normalized_claim.is_empty() {
            return Err(KnowledgeValidationError::EmptyClaim);
        }
        if self.claim_key != claim_key(&self.project_key, &self.claim) {
            return Err(KnowledgeValidationError::InvalidClaimKey);
        }
        if !(0.0..=1.0).contains(&self.confidence) || !self.confidence.is_finite() {
            return Err(KnowledgeValidationError::InvalidConfidence);
        }
        if self.revision == 0 {
            return Err(KnowledgeValidationError::InvalidRevision);
        }
        for timestamp in [&self.created_at, &self.updated_at, &self.verified_at] {
            DateTime::parse_from_rfc3339(timestamp)
                .map_err(|_| KnowledgeValidationError::InvalidTimestamp)?;
        }
        if !(1..=3).contains(&self.evidence.len()) {
            return Err(KnowledgeValidationError::InvalidEvidenceCount);
        }
        for evidence in &self.evidence {
            validate_evidence(evidence)?;
        }
        let mut seen = HashSet::new();
        self.evidence.retain(|e| {
            seen.insert((
                e.session_uid.clone(),
                e.locator.clone(),
                e.excerpt_sha256.clone(),
            ))
        });
        if self.evidence.is_empty() {
            return Err(KnowledgeValidationError::InvalidEvidenceCount);
        }
        Ok(())
    }
}
fn validate_evidence(e: &KnowledgeEvidence) -> Result<(), KnowledgeValidationError> {
    if e.session_uid.trim().is_empty() {
        return Err(KnowledgeValidationError::InvalidEvidenceCount);
    }
    Locator::parse(&e.locator)?;
    DateTime::parse_from_rfc3339(&e.observed_at)
        .map_err(|_| KnowledgeValidationError::InvalidTimestamp)?;
    if e.excerpt.chars().count() > EVIDENCE_MAX_CHARS {
        return Err(KnowledgeValidationError::UnsafeExcerpt);
    }
    if sanitize_knowledge_excerpt(&e.excerpt).as_deref() != Some(e.excerpt.as_str()) {
        return Err(KnowledgeValidationError::UnsafeExcerpt);
    }
    if !is_sha256(&e.excerpt_sha256) {
        return Err(KnowledgeValidationError::InvalidExcerptHash);
    }
    Ok(())
}
fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn is_uuid_v4(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && [8, 13, 18, 23].into_iter().all(|i| bytes[i] == b'-')
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| [8, 13, 18, 23].contains(&i) || b.is_ascii_hexdigit())
}
