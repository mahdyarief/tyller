use bytes::Bytes;
use http_body_util::Full;
use hyper::header::{HeaderValue, CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Response, StatusCode};
use tyller_workspace_core::confined::{Confine, ConfinedError, ConfinedRead};
use tyller_workspace_core::workspace::EntryKind;

use super::{http, MAX_FILE_BYTES};
use crate::modules::workspace::{backend_for, within, WorkspaceEnv};

pub(crate) enum Served {
    File { name: String, bytes: Vec<u8> },
    Listing(String),
    Redirect(String),
}

pub(crate) enum Failure {
    NotFound,
    Refused,
    TooLarge,
    Internal,
}

pub(crate) fn read_target(
    root: &str,
    workspace: &WorkspaceEnv,
    path: &str,
    segments: &[String],
) -> Result<Served, Failure> {
    let ws = backend_for(workspace);
    let target = http::join_root(root, segments);
    let meta = ws.metadata(&target).map_err(|_| Failure::NotFound)?;
    let file = if meta.kind == EntryKind::Dir {
        // Relative links on the page resolve against the folder only with
        // the slash; send the browser there first.
        if !path.ends_with('/') {
            return Ok(Served::Redirect(format!("{path}/")));
        }
        let canonical = ws.canonicalize(&target).map_err(|_| Failure::NotFound)?;
        if !within(workspace, &canonical, root) {
            return Err(Failure::Refused);
        }
        let index = http::join_root(&canonical, &["index.html".to_string()]);
        if ws.metadata(&index).is_ok_and(|m| m.kind == EntryKind::File) {
            index
        } else {
            crate::modules::fs::readable_in_workspace(&canonical, workspace)
                .map_err(|_| Failure::Refused)?;
            let entries = ws
                .read_dir(&canonical)
                .map_err(|_| Failure::Internal)?
                .into_iter()
                .map(|e| (e.name, e.kind == EntryKind::Dir))
                .collect();
            return Ok(Served::Listing(http::listing(path, entries)));
        }
    } else {
        target
    };
    if ws.metadata(&file).map_err(|_| Failure::NotFound)?.len > MAX_FILE_BYTES {
        return Err(Failure::TooLarge);
    }
    let read = ws
        .read_confined(
            &file,
            &ConfinedRead {
                roots: vec![Confine {
                    path: root.to_string(),
                    subtree: true,
                }],
                secret_policy: true,
                offset: 0,
                limit: MAX_FILE_BYTES,
            },
        )
        .map_err(|e| match e {
            ConfinedError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => Failure::NotFound,
            ConfinedError::Io(_) => Failure::Internal,
            _ => Failure::Refused,
        })?;
    crate::modules::fs::readable_in_workspace(&read.real_path, workspace)
        .map_err(|_| Failure::Refused)?;
    let name = read
        .real_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_string();
    Ok(Served::File {
        name,
        bytes: read.bytes,
    })
}

pub(super) fn body(
    status: StatusCode,
    content_type: &'static str,
    bytes: Vec<u8>,
    head: bool,
) -> Response<Full<Bytes>> {
    let length = bytes.len();
    let mut response = Response::new(Full::new(if head {
        Bytes::new()
    } else {
        Bytes::from(bytes)
    }));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    // Edits show on the next load, never a cached copy.
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    if head {
        headers.insert(hyper::header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    response
}

pub(super) fn plain(status: StatusCode, text: &'static str) -> Response<Full<Bytes>> {
    body(
        status,
        "text/plain; charset=utf-8",
        text.as_bytes().to_vec(),
        false,
    )
}
