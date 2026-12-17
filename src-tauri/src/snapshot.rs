use std::{collections::BTreeMap, fs, io, io::Write, path::Path};

use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::store::{ContextField, Project, ProjectDraft, ProjectStatus};

pub const FILE_NAME: &str = "projects.json";
const SCHEMA_VERSION: u32 = 2;

#[derive(Clone, Copy, Debug)]
pub struct Timestamp(pub i64);

impl Timestamp {
    pub fn parse(value: &str) -> Option<Self> {
        DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|time| Self(time.timestamp_millis()))
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let time = DateTime::from_timestamp_millis(self.0)
            .ok_or_else(|| serde::ser::Error::custom("timestamp is out of range"))?;
        let jst = FixedOffset::east_opt(9 * 60 * 60).expect("valid JST offset");
        serializer.serialize_str(
            &time
                .with_timezone(&jst)
                .to_rfc3339_opts(SecondsFormat::Millis, false),
        )
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Rfc3339(String),
            Milliseconds(i64),
        }

        match Repr::deserialize(deserializer)? {
            Repr::Rfc3339(value) => Self::parse(&value)
                .ok_or_else(|| serde::de::Error::custom("invalid RFC 3339 timestamp")),
            Repr::Milliseconds(value) => Ok(Self(value)),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedProject {
    pub id: String,
    #[serde(default)]
    pub task_review: crate::store::reviews::TaskReview,
    #[serde(flatten)]
    pub details: ProjectDraft,
    pub sources: Vec<String>,
    pub updated_at: Timestamp,
    pub last_activity: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    context_sources: BTreeMap<ContextField, ExportedContextSource>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedContextSource {
    sources: Vec<String>,
    inferred_at: Timestamp,
}

impl From<Project> for ExportedProject {
    fn from(project: Project) -> Self {
        Self {
            id: project.id,
            task_review: project.task_review,
            details: project.details,
            sources: project.sources,
            updated_at: Timestamp(project.updated_at),
            last_activity: project.last_activity.map(Timestamp),
            context_sources: project
                .context_sources
                .into_iter()
                .map(|(field, source)| {
                    (
                        field,
                        ExportedContextSource {
                            sources: source.sources,
                            inferred_at: Timestamp(source.inferred_at),
                        },
                    )
                })
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct StatusDefinition {
    value: Option<ProjectStatus>,
    label: &'static str,
    description: &'static str,
}

#[derive(Serialize)]
struct StatusDefinitions {
    values: [StatusDefinition; ProjectStatus::ALL.len()],
    unset: StatusDefinition,
}

impl StatusDefinitions {
    fn current() -> Self {
        use ProjectStatus::*;

        Self {
            values: ProjectStatus::ALL.map(|status| {
                let (label, description) = match status {
                    NotStarted => (
                        "未着手",
                        "取り組むことは決まっているが、作業はまだ始まっていない。",
                    ),
                    InProgress => ("進行中", "作業を進めている。"),
                    Waiting => ("対応待ち", "返信、承認、依存作業の完了などを待っている。"),
                    OnHold => (
                        "保留",
                        "作業をいったん止めると決め、再開条件が揃うまで保留している。",
                    ),
                    Completed => ("完了", "設定したプロジェクトの目標を達成した。"),
                };
                StatusDefinition {
                    value: Some(status),
                    label,
                    description,
                }
            }),
            unset: StatusDefinition {
                value: None,
                label: "未設定",
                description: "ステータスがまだ設定されていない。最終活動日時から状態を推測しない。",
            },
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    schema_version: u32,
    pub exported_at: Timestamp,
    pub last_scan_at: Option<Timestamp>,
    #[serde(skip_deserializing, default = "StatusDefinitions::current")]
    status_definitions: StatusDefinitions,
    pub projects: Vec<ExportedProject>,
}

impl Snapshot {
    pub fn current(projects: Vec<Project>, last_scan: Option<i64>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            exported_at: Timestamp(Utc::now().timestamp_millis()),
            last_scan_at: last_scan.map(Timestamp),
            status_definitions: StatusDefinitions::current(),
            projects: projects.into_iter().map(ExportedProject::from).collect(),
        }
    }
}

pub fn read(path: &Path) -> io::Result<Snapshot> {
    let mut snapshot: Snapshot = serde_json::from_slice(&fs::read(path)?)?;
    if !matches!(snapshot.schema_version, 1 | SCHEMA_VERSION) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported atlas-cue snapshot schema version",
        ));
    }
    snapshot.schema_version = SCHEMA_VERSION;
    Ok(snapshot)
}

pub fn write(path: &Path, snapshot: &Snapshot) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut file, snapshot)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
