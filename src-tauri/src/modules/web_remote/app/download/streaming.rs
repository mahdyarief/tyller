//! Streamed response bodies, and the responses that carry them.

use super::*;

// ── streamed response bodies ───────────────────────────────────────────

fn channel_body(rx: mpsc::Receiver<Bytes>) -> Body {
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<_, std::convert::Infallible>(Frame::data(chunk)), rx))
    });
    StreamBody::new(stream).boxed()
}

pub(super) struct ChannelWriter {
    pub(super) tx: mpsc::Sender<Bytes>,
}

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tx
            .blocking_send(Bytes::copy_from_slice(buf))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the browser went away"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn stream_file(ws: Arc<dyn Workspace>, path: String, start: u64, length: u64) -> Body {
    let (tx, rx) = mpsc::channel::<Bytes>(STREAM_SLOTS);
    tauri::async_runtime::spawn_blocking(move || {
        let roots = vec![Confine {
            path: path.clone(),
            subtree: false,
        }];
        let end = start.saturating_add(length);
        let mut offset = start;
        while offset < end {
            let want = (end - offset).min(STREAM_CHUNK_BYTES as u64) as usize;
            let read = ws.read_confined(
                &path,
                &ConfinedRead {
                    roots: roots.clone(),
                    secret_policy: true,
                    offset,
                    limit: want as u64,
                },
            );
            match read {
                Ok(outcome) => {
                    let take = outcome.bytes.len().min(want);
                    if take == 0 {
                        break;
                    }
                    if tx
                        .blocking_send(Bytes::from(outcome.bytes[..take].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                    offset += take as u64;
                    if take < want {
                        break;
                    }
                }
                Err(error) => {
                    log::warn!("download of {path} stopped: {error}");
                    break;
                }
            }
        }
    });
    channel_body(rx)
}

fn common_headers(response: &mut Response<Body>, name: &str) {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, "no-store".parse().unwrap());
    if let Ok(value) = content_disposition(name).parse() {
        headers.insert(CONTENT_DISPOSITION, value);
    }
}

pub(super) fn file_response(
    grant: &DownloadGrant,
    range_header: Option<&hyper::header::HeaderValue>,
    head: bool,
) -> Response<Body> {
    let Some(path) = grant.file.clone() else {
        return secure(text(StatusCode::NOT_FOUND, "Download not found."));
    };
    let ws = backend_for(&grant.workspace);
    let size = match ws.metadata(&path) {
        Ok(meta) if meta.kind == EntryKind::File => meta.len,
        _ => return secure(text(StatusCode::NOT_FOUND, "Download not found.")),
    };
    let range = match range_header {
        Some(value) => match value
            .to_str()
            .ok()
            .map(|raw| http_range::HttpRange::parse(raw, size))
        {
            Some(Ok(ranges)) if ranges.len() == 1 => Some((ranges[0].start, ranges[0].length)),
            _ => {
                return secure(text(StatusCode::RANGE_NOT_SATISFIABLE, "Invalid range."));
            }
        },
        None => None,
    };
    let (start, length) = range.unwrap_or((0, size));
    let status = if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let body = if head {
        full(Vec::new())
    } else {
        stream_file(ws, path, start, length)
    };
    let mut response = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(CONTENT_LENGTH, length)
        .header(ACCEPT_RANGES, "bytes")
        .body(body)
        .unwrap();
    common_headers(&mut response, &grant.name);
    if let Some((start, length)) = range {
        let end = start.saturating_add(length).saturating_sub(1);
        response.headers_mut().insert(
            CONTENT_RANGE,
            format!("bytes {start}-{end}/{size}").parse().unwrap(),
        );
    }
    secure(response)
}

pub(super) fn zip_response(grant: DownloadGrant, head: bool) -> Response<Body> {
    let name = grant.name.clone();
    let body = if head {
        full(Vec::new())
    } else {
        let (tx, rx) = mpsc::channel::<Bytes>(STREAM_SLOTS);
        let workspace = grant.workspace.clone();
        let sources = grant.sources.clone();
        let for_log = name.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let ws = backend_for(&workspace);
            if let Err(error) = write_zip(&*ws, &sources, ChannelWriter { tx }) {
                // A dropped receiver is the browser going away; anything else
                // is worth a warning, but the response is already streaming.
                if error.kind() != io::ErrorKind::BrokenPipe {
                    log::warn!("zip download of {for_log} stopped: {error}");
                }
            }
        });
        channel_body(rx)
    };
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/zip")
        .body(body)
        .unwrap();
    common_headers(&mut response, &name);
    secure(response)
}
