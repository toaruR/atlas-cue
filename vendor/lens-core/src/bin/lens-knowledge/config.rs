use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use lens_core::project::normalize;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{Client, Project};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnowledgeDelivery {
    enabled_projects: Vec<PathBuf>,
}

pub(super) fn delivery_enabled(data_dir: &Path, project: &Project) -> bool {
    let Ok(bytes) = fs::read(data_dir.join("knowledge-delivery.json")) else {
        return false;
    };
    let json = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let Ok(settings) = serde_json::from_slice::<KnowledgeDelivery>(json) else {
        return false;
    };
    settings.enabled_projects.iter().any(|path| {
        path.is_absolute()
            && path
                .to_str()
                .and_then(|text| normalize(text, None))
                .is_some_and(|candidate| candidate.key == project.key)
            && fs::canonicalize(path).is_ok_and(|root| root == project.root)
    })
}

pub(super) fn update(
    client: Client,
    executable: &Path,
    root: &Path,
    install: bool,
) -> io::Result<(PathBuf, bool)> {
    let relative = match client {
        Client::Codex => ".codex/hooks.json",
        Client::Claude => ".claude/settings.local.json",
        Client::Antigravity => ".agents/hooks.json",
    };
    let path = root.join(relative);
    let parent = path.parent().expect("config has a parent");
    if install {
        fs::create_dir_all(parent)?;
    }
    match fs::canonicalize(parent) {
        Ok(actual) if actual == parent => {}
        Err(error) if !install && error.kind() == io::ErrorKind::NotFound => {
            return Ok((path, false));
        }
        _ => {
            return Err(invalid(
                "Hook configuration directory redirects to a different path",
            ))
        }
    }
    let original = read_config(&path)?;
    if !install && original.is_none() {
        return Ok((path, false));
    }
    let mut document = match original.as_deref() {
        Some(bytes) => serde_json::from_slice(bytes).map_err(io::Error::other)?,
        None => Map::new(),
    };
    let key = if client == Client::Antigravity {
        "agent-session-lens"
    } else {
        "hooks"
    };
    if !install && !document.contains_key(key) {
        return Ok((path, false));
    }
    let group = document
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| invalid("Expected a hook configuration object"))?;
    if !install && !group.contains_key("SessionStart") {
        return Ok((path, false));
    }
    let hooks = group
        .entry("SessionStart")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| invalid("Expected a SessionStart hook array"))?;

    let handler = handler(client, executable, root)?;
    let entry = if client == Client::Antigravity {
        handler
    } else {
        json!({"matcher": "startup", "hooks": [handler]})
    };
    if install {
        if hooks.contains(&entry) {
            return Ok((path, false));
        }
        hooks.push(entry);
    } else {
        let before = hooks.len();
        hooks.retain(|value| value != &entry);
        if before == hooks.len() {
            return Ok((path, false));
        }
    }

    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    if original.is_some() {
        tmp.as_file()
            .set_permissions(fs::metadata(&path)?.permissions())?;
    }
    serde_json::to_writer_pretty(&mut tmp, &document)?;
    writeln!(tmp)?;
    tmp.as_file().sync_all()?;
    if read_config(&path)? != original {
        return Err(invalid(
            "Hook configuration changed during setup. Retry the command",
        ));
    }
    tmp.persist(&path).map_err(|error| error.error)?;
    Ok((path, true))
}

fn read_config(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(invalid("Hook configuration must be a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn handler(client: Client, executable: &Path, root: &Path) -> io::Result<Value> {
    let executable = executable
        .to_str()
        .ok_or_else(|| invalid("Executable path must be UTF-8"))?;
    let root = root
        .to_str()
        .ok_or_else(|| invalid("Project path must be UTF-8"))?;
    if client == Client::Claude {
        // Claude Code's exec form passes paths unchanged and needs no shell.
        return Ok(json!({
            "type": "command",
            "command": executable,
            "args": ["session-start", client.name(), root],
            "timeout": 5
        }));
    }
    Ok(json!({
        "type": "command",
        "command": shell_command(executable, client.name(), root)?,
        "timeout": 5
    }))
}

#[cfg(windows)]
fn shell_command(executable: &str, client: &str, root: &str) -> io::Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};

    let powershell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|path| path.is_file())
        .and_then(|path| path.to_str().map(|text| text.replace('\\', "/")))
        .filter(|path| {
            path.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b":/._-".contains(&byte))
        })
        .ok_or_else(|| invalid("Cannot locate Windows PowerShell under SystemRoot"))?;

    // Clients may start hooks through cmd.exe, PowerShell, or bash. Pass only
    // shell-neutral characters to the outer shell, and avoid project-local PATH lookup.
    let executable = executable.replace('\'', "''");
    let root = root.replace('\'', "''");
    let script = format!(
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new(); \
         & '{executable}' session-start {client} '{root}'; exit $LASTEXITCODE"
    );
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    Ok(format!(
        "{powershell} -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}"
    ))
}

#[cfg(not(windows))]
fn shell_command(executable: &str, client: &str, root: &str) -> io::Result<String> {
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\"'\"'"));
    Ok(format!(
        "{} session-start {client} {}",
        quote(executable),
        quote(root)
    ))
}
