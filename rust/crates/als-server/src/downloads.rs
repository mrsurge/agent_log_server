//! Issue short-lived attachment capabilities only for persisted assistant links.
use crate::state::AppState;
use anyhow::{Context, Result, ensure};
use axum::{
    body::Body,
    extract::{Path as Param, State},
    http::{StatusCode, header},
    response::Response,
};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use pulldown_cmark::{Event, Parser, Tag};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, Read},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

const TTL: Duration = Duration::from_secs(600);
const MAX_GRANTS: usize = 256;

#[derive(Deserialize)]
pub(crate) struct Request {
    conversation_id: String,
    path: String,
}

#[derive(Clone)]
struct Grant {
    path: PathBuf,
    name: String,
    issued: Instant,
    metadata: Arc<fs::Metadata>,
}

#[derive(Clone, Default)]
pub struct DownloadStore(Arc<Mutex<HashMap<String, Grant>>>);

fn assistant_link(row: &Value, path: &str) -> bool {
    let role = row["role"].as_str();
    if role.is_some_and(|r| r != "assistant")
        || !(role == Some("assistant")
            || matches!(
                row["type"].as_str(),
                Some("assistant_finalize" | "assistant_end")
            ))
    {
        return false;
    }
    let Some(text) = row["text"].as_str() else {
        return false;
    };
    if !text.contains("](") && !text.contains("]:") {
        return false;
    }
    Parser::new(text).any(|event| {
        let Event::Start(Tag::Link { dest_url, .. }) = event else {
            return false;
        };
        let href = dest_url.strip_prefix("file://").unwrap_or(&dest_url);
        !href.contains(['?', '#'])
            && percent_decode_str(href)
                .decode_utf8()
                .is_ok_and(|s| s == path)
    })
}

fn linked(mut reader: impl BufRead, path: &str) -> Result<bool> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(4 * 1024 * 1024)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(false);
        }
        if !line.ends_with(b"\n") && !reader.fill_buf()?.is_empty() {
            reader.skip_until(b'\n')?;
            continue;
        }
        if line.contains(&b']')
            && serde_json::from_slice::<Value>(&line).is_ok_and(|row| assistant_link(&row, path))
        {
            return Ok(true);
        }
    }
}

fn roots(state: &AppState) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(project) = state.host_ui.snapshot().ok().and_then(|s| s.project_root) {
        roots.push(PathBuf::from(project));
    } else if state.framework_pipe.is_none()
        && let Ok(cwd) = std::env::current_dir()
    {
        roots.push(cwd);
    }
    if let Some(extra) = std::env::var_os("ALS_DOWNLOAD_ROOTS") {
        roots.extend(std::env::split_paths(&extra))
    }
    roots
        .into_iter()
        .filter(|p| p.is_absolute())
        .filter_map(|p| p.canonicalize().ok())
        .filter(|p| p.parent().is_some() && p.is_dir())
        .collect()
}

fn grant(path: &Path, roots: &[PathBuf]) -> Result<Grant> {
    ensure!(
        path.is_absolute() && !path.components().any(|c| c == Component::ParentDir),
        "absolute path required"
    );
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid name")?
        .to_owned();
    ensure!(
        !name.chars().any(char::is_control) && !name.contains('\\'),
        "invalid name"
    );
    let canonical = path.canonicalize()?;
    ensure!(
        roots.iter().any(|root| canonical.starts_with(root)),
        "outside allowed roots"
    );
    let metadata = fs::metadata(&canonical)?;
    ensure!(metadata.is_file(), "not a regular file");
    Ok(Grant {
        path: canonical,
        name,
        issued: Instant::now(),
        metadata: Arc::new(metadata),
    })
}

impl DownloadStore {
    fn insert(&self, g: Grant) -> Result<String> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).context("download token")?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut grants = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("downloads unavailable"))?;
        grants.retain(|_, item| item.issued.elapsed() < TTL);
        if grants.len() >= MAX_GRANTS
            && let Some(oldest) = grants
                .iter()
                .min_by_key(|(_, v)| v.issued)
                .map(|(key, _)| key.clone())
        {
            grants.remove(&oldest);
        }
        grants.insert(token.clone(), g);
        Ok(token)
    }
    fn get(&self, token: &str) -> Option<Grant> {
        self.0
            .lock()
            .ok()?
            .get(token)
            .filter(|g| g.issued.elapsed() < TTL)
            .cloned()
    }
}

pub(crate) fn issue(state: &AppState, req: Request) -> Result<Value> {
    ensure!(
        req.path.len() <= 4096
            && req.path.starts_with('/')
            && !req.path.starts_with("//")
            && !req.path.ends_with('/')
            && !req
                .path
                .rsplit_once(':')
                .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            && !matches!(req.conversation_id.as_str(), "." | ".."),
        "invalid request"
    );
    ensure!(
        linked(
            state
                .conversations
                .transcript_reader(&req.conversation_id)?,
            &req.path
        )?,
        "not an assistant link"
    );
    let item = grant(Path::new(&req.path), &roots(state))?;
    Ok(json!({"token":state.downloads.insert(item)?}))
}

fn open(g: &Grant, roots: &[PathBuf]) -> Result<File> {
    let current = grant(&g.path, roots)?;
    ensure!(current.path == g.path, "changed location");
    let file = File::open(&g.path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.len() == g.metadata.len()
            && meta.modified()? == g.metadata.modified()?,
        "changed file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.dev() == g.metadata.dev() && meta.ino() == g.metadata.ino(),
            "replaced file"
        );
    }
    Ok(file)
}

pub(crate) async fn serve(
    State(state): State<AppState>,
    Param(token): Param<String>,
) -> Result<Response, StatusCode> {
    let g = state.downloads.get(&token).ok_or(StatusCode::NOT_FOUND)?;
    let len = g.metadata.len();
    let encoded = utf8_percent_encode(&g.name, NON_ALPHANUMERIC).to_string();
    let fallback: String = g
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " .-_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let file = tokio::task::spawn_blocking(move || open(&g, &roots(&state)))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let stream = ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(len), 64 * 1024);
    Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, len)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}"),
        )
        .header(header::CACHE_CONTROL, "private, no-store")
        .header("x-content-type-options", "nosniff")
        .body(Body::from_stream(stream))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        AdapterConfig, FrameworkShellConfig, ServerConfig, SocketIoSerializer, TranscriptTransport,
    };
    use als_dto::RuntimeRoots;

    #[test]
    fn assistant_only_and_no_code_or_line_references() {
        for row in [
            json!({"role":"user","text":"[a](/file)"}),
            json!({"role":"assistant","text":"[a](/file#L2)"}),
            json!({"role":"assistant","text":"`[a](/file)`"}),
            json!({"role":"assistant","text":"[a](https://host/file)"}),
        ] {
            assert!(!assistant_link(&row, "/file"));
        }
        assert!(assistant_link(
            &json!({"type":"assistant_finalize","text":"[a](/one%20two)"}),
            "/one two"
        ));
    }

    #[tokio::test]
    async fn transcript_to_attachment() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        let file = project.join("résumé one.zip");
        fs::write(&file, b"binary\0data").unwrap();
        let state = AppState::new(ServerConfig {
            host: "127.0.0.1".into(),
            port: 0,
            extensions_dir: root.join("extensions"),
            roots: RuntimeRoots {
                data_dir: root.join("data"),
                cache_dir: root.join("cache"),
                config_dir: root.join("config"),
                static_dir: root.join("static"),
            },
            adapters: AdapterConfig {
                python_bin: "python".into(),
            },
            framework_shells: FrameworkShellConfig::default(),
            socketio_serializer: SocketIoSerializer::Msgpack,
            transcript_transport: TranscriptTransport::Stream,
        });
        state
            .host_ui
            .set_project_root(Some(project.display().to_string()), true)
            .unwrap();
        let id = state
            .conversations
            .create(Default::default())
            .unwrap()
            .conversation_id;
        let request = || Request {
            conversation_id: id.clone(),
            path: file.display().to_string(),
        };
        assert!(issue(&state, request()).is_err());
        state
            .conversations
            .append_transcript(
                &id,
                json!({"role":"assistant","text":format!("[report](<{}>)",file.display())}),
            )
            .unwrap();
        let token = issue(&state, request()).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        let response = serve(State(state.clone()), Param(token.clone()))
            .await
            .unwrap();
        assert!(
            response.headers()[header::CONTENT_DISPOSITION]
                .to_str()
                .unwrap()
                .contains("filename*=UTF-8''r%C3%A9sum%C3%A9%20one")
        );
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 100)
                .await
                .unwrap()
                .as_ref(),
            b"binary\0data"
        );
        fs::write(&file, b"changed").unwrap();
        assert_eq!(
            serve(State(state.clone()), Param(token.clone()))
                .await
                .unwrap_err(),
            StatusCode::NOT_FOUND
        );
        state
            .downloads
            .0
            .lock()
            .unwrap()
            .get_mut(&token)
            .unwrap()
            .issued -= TTL;
        assert!(state.downloads.get(&token).is_none());
        let allowed = [project.canonicalize().unwrap()];
        assert!(grant(&project, &allowed).is_err());
        let external = root.join("secret");
        fs::write(&external, b"private").unwrap();
        assert!(grant(&external, &allowed).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(external, project.join("link")).unwrap();
            assert!(grant(&project.join("link"), &allowed).is_err());
        }
    }
}
