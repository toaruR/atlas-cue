//! Pure extraction filtering and debounce coordination for project knowledge.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, SystemTime},
};

use crate::{
    clock::Clock,
    consts::{CLAIM_MAX_CHARS, EXTRACTION_DEBOUNCE_SECS, EXTRACT_MIN_CONFIDENCE},
    knowledge::{normalize_text, KnowledgeEvidence, KnowledgeKind, Locator},
    redact::sanitize_knowledge_excerpt,
};

pub const KNOWLEDGE_SOURCE_PARTIAL: &str = "knowledge_source_partial";
pub const KNOWLEDGE_REDACTION_REJECTED: &str = "knowledge_redaction_rejected";
pub const KNOWLEDGE_EXTRACTOR_INVALID: &str = "knowledge_extractor_invalid";

/// Injectable clock used only by the extraction debounce rule.
pub trait KnowledgeClock: Send + Sync {
    fn now(&self) -> SystemTime;
}

impl<T: Clock + ?Sized> KnowledgeClock for T {
    fn now(&self) -> SystemTime {
        Clock::now(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateEvidence {
    pub session_uid: String,
    pub source: String,
    pub locator: String,
    pub excerpt: String,
    pub observed_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KnowledgeCandidate {
    pub claim: String,
    pub kind: KnowledgeKind,
    pub confidence: f64,
    pub evidence: Vec<CandidateEvidence>,
}

/// Evidence for adapters whose records are ordered steps in a database.
pub(crate) fn verified_step(
    source: &str,
    session_uid: &str,
    step: u64,
    text: &str,
    observed_at: &str,
) -> Option<KnowledgeCandidate> {
    let lower = text.to_ascii_lowercase();
    let verified = [
        "test passed",
        "tests passed",
        "exit 0",
        "verified",
        "confirmed",
    ]
    .iter()
    .any(|marker| lower.contains(marker));
    (step > 0 && verified).then(|| KnowledgeCandidate {
        claim: text.to_owned(),
        kind: KnowledgeKind::Fact,
        confidence: 0.9,
        evidence: vec![CandidateEvidence {
            session_uid: session_uid.to_owned(),
            source: source.to_owned(),
            locator: format!("step:{step}"),
            excerpt: text.to_owned(),
            observed_at: observed_at.to_owned(),
        }],
    })
}

/// Candidate after pure validation and evidence sanitation; safe to pass to the store layer.
#[derive(Debug, Clone, PartialEq)]
pub struct SafeKnowledgeCandidate {
    pub claim: String,
    pub kind: KnowledgeKind,
    pub confidence: f64,
    pub evidence: Vec<KnowledgeEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceCompleteness {
    Complete,
    Partial,
    Unknown,
    LogShrunk,
    ForkBoundaryUnknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtractionInput {
    pub session_uid: String,
    pub project_key: Option<String>,
    pub last_activity_at: SystemTime,
    pub ordinal: u64,
    pub completeness: SourceCompleteness,
    pub candidate: KnowledgeCandidate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionWatermark {
    pub ordinal: u64,
    pub project_key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtractionResult {
    pub candidates: Vec<SafeKnowledgeCandidate>,
    pub watermark_advanced: bool,
    pub diagnostics: Vec<&'static str>,
}

/// Pure candidate filtering. `is_resolved_project` is supplied by the caller's resolver;
/// no claim content, path, title, or timestamp is used to infer project ownership.
pub fn filter_candidate(
    candidate: KnowledgeCandidate,
    is_resolved_project: bool,
) -> Result<SafeKnowledgeCandidate, &'static str> {
    if !is_resolved_project
        || candidate.confidence < EXTRACT_MIN_CONFIDENCE
        || candidate.confidence > 1.0
        || !candidate.confidence.is_finite()
        || normalize_text(&candidate.claim).is_empty()
        || candidate.claim.chars().count() > CLAIM_MAX_CHARS
        || !(1..=3).contains(&candidate.evidence.len())
        || rejected_claim(&candidate.claim)
    {
        return Err(KNOWLEDGE_EXTRACTOR_INVALID);
    }

    let mut evidence = Vec::with_capacity(candidate.evidence.len());
    for item in candidate.evidence {
        if Locator::parse(&item.locator).is_err()
            || item.session_uid.trim().is_empty()
            || chrono::DateTime::parse_from_rfc3339(&item.observed_at).is_err()
        {
            return Err(KNOWLEDGE_EXTRACTOR_INVALID);
        }
        let Some(excerpt) = sanitize_knowledge_excerpt(&item.excerpt) else {
            return Err(KNOWLEDGE_REDACTION_REJECTED);
        };
        use sha2::{Digest, Sha256};
        evidence.push(KnowledgeEvidence {
            session_uid: item.session_uid,
            source: item.source,
            locator: item.locator,
            excerpt_sha256: format!("{:x}", Sha256::digest(excerpt.as_bytes())),
            excerpt,
            observed_at: item.observed_at,
        });
    }
    Ok(SafeKnowledgeCandidate {
        claim: candidate.claim,
        kind: candidate.kind,
        confidence: candidate.confidence,
        evidence,
    })
}

/// The adapters mark speculative/error-only records as low confidence.  Keep this small
/// lexical backstop in the pure boundary so a malformed adapter candidate cannot promote a
/// question, error report, or explicit speculation by merely claiming high confidence.
fn rejected_claim(claim: &str) -> bool {
    let normalized = normalize_text(claim).to_ascii_lowercase();
    normalized.ends_with('?')
        || [
            "maybe", "might", "probably", "guess", "speculat", "error", "failed", "failure",
        ]
        .iter()
        .any(|token| normalized.contains(token))
}

/// Debounces complete sources and retains no unsafe candidate material on rejection.
pub struct KnowledgeCoordinator {
    clock: Arc<dyn KnowledgeClock>,
    watermarks: BTreeMap<String, ExtractionWatermark>,
}

impl KnowledgeCoordinator {
    pub fn new(clock: Arc<dyn KnowledgeClock>) -> Self {
        Self {
            clock,
            watermarks: BTreeMap::new(),
        }
    }

    pub fn watermarks(&self) -> &BTreeMap<String, ExtractionWatermark> {
        &self.watermarks
    }

    pub fn process(&mut self, input: ExtractionInput) -> ExtractionResult {
        if input.completeness != SourceCompleteness::Complete {
            return ExtractionResult {
                candidates: Vec::new(),
                watermark_advanced: false,
                diagnostics: vec![KNOWLEDGE_SOURCE_PARTIAL],
            };
        }
        let Some(project_key) = input.project_key.filter(|key| !key.trim().is_empty()) else {
            return ExtractionResult {
                candidates: Vec::new(),
                watermark_advanced: false,
                diagnostics: Vec::new(),
            };
        };
        if self
            .watermarks
            .get(&input.session_uid)
            .is_some_and(|mark| input.ordinal <= mark.ordinal)
            || self
                .clock
                .now()
                .duration_since(input.last_activity_at)
                .unwrap_or_default()
                < Duration::from_secs(EXTRACTION_DEBOUNCE_SECS as u64)
        {
            return ExtractionResult {
                candidates: Vec::new(),
                watermark_advanced: false,
                diagnostics: Vec::new(),
            };
        }
        match filter_candidate(input.candidate, true) {
            Ok(candidate) => {
                self.watermarks.insert(
                    input.session_uid,
                    ExtractionWatermark {
                        ordinal: input.ordinal,
                        project_key,
                    },
                );
                ExtractionResult {
                    candidates: vec![candidate],
                    watermark_advanced: true,
                    diagnostics: Vec::new(),
                }
            }
            Err(code) => ExtractionResult {
                candidates: Vec::new(),
                watermark_advanced: false,
                diagnostics: vec![code],
            },
        }
    }
}
