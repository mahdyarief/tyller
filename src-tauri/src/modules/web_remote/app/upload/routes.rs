//! The HTTP routes of an upload.

use super::*;

const MAX_BEGIN_BYTES: usize = 1024 * 1024;

/// `POST /api/app/upload`, `PUT /api/app/upload/<id>?file=&offset=`,
/// `PUT /api/app/upload/<id>/batch?files=…`, `POST /api/app/upload/<id>/finish`,
/// `DELETE /api/app/upload/<id>`.
pub(crate) async fn handle(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    if let Some(refusal) = same_client(request.headers()) {
        return refusal;
    }
    let Some(transfers) = &deps.transfers else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Transfers are unavailable.",
        ));
    };
    let caller = match authorize_app_request(deps, &request, CommandClass::Write) {
        Ok(caller) => caller,
        Err(response) => return *response,
    };
    if let Err(response) = transfers.admit(&caller.id) {
        return *response;
    }
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let route = match (method.clone(), path.as_str()) {
        (Method::POST, "/api/app/upload") => Route::Begin,
        (Method::PUT, _) => match upload_batch_id_from(&path) {
            Some(id) => Route::Batch(id.to_string()),
            None => match upload_id_from(&path) {
                Some(id) => Route::Chunk(id.to_string()),
                None => return secure(text(StatusCode::NOT_FOUND, "Not found.")),
            },
        },
        (Method::POST, _) => match upload_id_from(&path) {
            Some(id) if path.ends_with("/finish") => Route::Finish(id.to_string()),
            _ => return secure(text(StatusCode::NOT_FOUND, "Not found.")),
        },
        (Method::DELETE, _) => match upload_id_from(&path) {
            Some(id) => Route::Abort(id.to_string()),
            None => return secure(text(StatusCode::NOT_FOUND, "Not found.")),
        },
        _ => {
            return secure(text(
                StatusCode::METHOD_NOT_ALLOWED,
                "Unsupported transfer request.",
            ))
        }
    };

    match route {
        Route::Begin => begin(deps, transfers, request, &caller.id).await,
        Route::Chunk(id) => chunk(transfers, request, &caller.id, &id).await,
        Route::Batch(id) => batch(transfers, request, &caller.id, &id).await,
        Route::Finish(id) => {
            // The import copies the whole tree (over SSH for a server
            // workspace): never on the server's async threads.
            let uploads = Arc::clone(&transfers.uploads);
            let device = caller.id.clone();
            match on_worker(move || uploads.finish(&id, &device)).await {
                Ok(entries) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "entries": entries }),
                )),
                Err(error) => refuse(error),
            }
        }
        Route::Abort(id) => {
            let uploads = Arc::clone(&transfers.uploads);
            let device = caller.id.clone();
            let aborted = on_worker(move || uploads.abort(&id, &device)).await;
            match aborted {
                Ok(()) => secure(
                    Response::builder()
                        .status(StatusCode::NO_CONTENT)
                        .body(full(Vec::new()))
                        .unwrap(),
                ),
                Err(error) => refuse(error),
            }
        }
    }
}

enum Route {
    Begin,
    Chunk(String),
    Batch(String),
    Finish(String),
    Abort(String),
}

/// `/api/app/upload/<id>` and `/api/app/upload/<id>/finish` both name an id.
fn upload_id_from(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/api/app/upload/")?;
    let id = rest.split('/').next()?;
    if id.is_empty() {
        return None;
    }
    Some(id)
}

/// `/api/app/upload/<id>/batch` names an id; the indices are in the query.
fn upload_batch_id_from(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/api/app/upload/")?;
    let (id, tail) = rest.split_once('/')?;
    if tail != "batch" || id.is_empty() {
        return None;
    }
    Some(id)
}

async fn begin(
    deps: &Deps,
    transfers: &Arc<super::super::transfers::Transfers>,
    request: Request<ReqBody>,
    device: &str,
) -> Response<Body> {
    let Some(relay) = &deps.relay else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Relay sessions are unavailable.",
        ));
    };
    let bytes = match read_limited(request.into_body(), MAX_BEGIN_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    let Ok(request) = serde_json::from_slice::<BeginRequest>(&bytes) else {
        return secure(text(StatusCode::BAD_REQUEST, "Invalid upload request."));
    };
    if relay.lookup(&request.session, device).is_none() {
        return secure(text(StatusCode::NOT_FOUND, "Session not found."));
    }
    let owner = Owner {
        device: device.to_string(),
        session: request.session.clone(),
    };
    let uploads = Arc::clone(&transfers.uploads);
    match on_worker(move || uploads.begin(request, owner, Instant::now())).await {
        Ok(begun) => secure(json(StatusCode::OK, &begun)),
        Err(error) => refuse(error),
    }
}

async fn chunk(
    transfers: &super::super::transfers::Transfers,
    request: Request<ReqBody>,
    device: &str,
    upload_id: &str,
) -> Response<Body> {
    let query = request.uri().query().unwrap_or_default();
    let Some(file_index) = query_param(query, "file").and_then(|v| v.parse::<usize>().ok()) else {
        return secure(text(StatusCode::BAD_REQUEST, "Missing chunk file index."));
    };
    let Some(offset) = query_param(query, "offset").and_then(|v| v.parse::<u64>().ok()) else {
        return secure(text(StatusCode::BAD_REQUEST, "Missing chunk offset."));
    };
    let bytes = match read_limited(request.into_body(), UPLOAD_CHUNK_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    let uploads = Arc::clone(&transfers.uploads);
    let (upload_id, device) = (upload_id.to_string(), device.to_string());
    match on_worker(move || {
        uploads.write_chunk(
            &upload_id,
            &device,
            file_index,
            offset,
            &bytes,
            Instant::now(),
        )
    })
    .await
    {
        Ok(received) => secure(json(
            StatusCode::OK,
            &serde_json::json!({ "received": received }),
        )),
        Err(error) => refuse(error),
    }
}

async fn batch(
    transfers: &super::super::transfers::Transfers,
    request: Request<ReqBody>,
    device: &str,
    upload_id: &str,
) -> Response<Body> {
    let query = request.uri().query().unwrap_or_default();
    let Some(files) = query_param(query, "files") else {
        return secure(text(StatusCode::BAD_REQUEST, "Missing batch file indices."));
    };
    let Some(indices) = parse_index_list(files) else {
        return secure(text(StatusCode::BAD_REQUEST, "Invalid batch file indices."));
    };
    let bytes = match read_limited(request.into_body(), UPLOAD_CHUNK_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    let uploads = Arc::clone(&transfers.uploads);
    let (upload_id, device) = (upload_id.to_string(), device.to_string());
    match on_worker(move || {
        uploads.write_batch(&upload_id, &device, &indices, &bytes, Instant::now())
    })
    .await
    {
        Ok(BatchOutcome::Complete(files)) => {
            secure(json(StatusCode::OK, &serde_json::json!({ "files": files })))
        }
        Ok(BatchOutcome::Partial(files)) => secure(json(
            StatusCode::INTERNAL_SERVER_ERROR,
            &serde_json::json!({ "files": files }),
        )),
        Err(error) => refuse(error),
    }
}

/// `files=0,1,2` → `[0, 1, 2]`; any empty or non-numeric part is refused.
fn parse_index_list(value: &str) -> Option<Vec<usize>> {
    if value.is_empty() {
        return None;
    }
    let mut indices = Vec::new();
    for part in value.split(',') {
        indices.push(part.parse::<usize>().ok()?);
    }
    Some(indices)
}

/// Runs upload work (file writes, fsync, the import) on a blocking worker:
/// on the server's async threads it would stall every other request,
/// terminal output included.
async fn on_worker<T, F>(work: F) -> Result<T, UploadError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, UploadError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(UploadError::Internal(error.to_string())))
}

fn query_param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if key == name {
            Some(value)
        } else {
            None
        }
    })
}

async fn read_limited(body: ReqBody, limit: usize) -> Result<Vec<u8>, Box<Response<Body>>> {
    match Limited::new(body, limit).collect().await {
        Ok(collected) => Ok(collected.to_bytes().to_vec()),
        Err(_) => Err(Box::new(secure(text(
            StatusCode::PAYLOAD_TOO_LARGE,
            "That request body is too large.",
        )))),
    }
}

fn refuse(error: UploadError) -> Response<Body> {
    match error {
        UploadError::BadRequest(message) => secure(text(StatusCode::BAD_REQUEST, &message)),
        UploadError::Forbidden(message) => secure(text(StatusCode::FORBIDDEN, &message)),
        UploadError::NotFound => secure(text(StatusCode::NOT_FOUND, "Upload not found.")),
        UploadError::Conflict { received } => secure(json(
            StatusCode::CONFLICT,
            &serde_json::json!({ "received": received }),
        )),
        UploadError::BatchConflict { files } => secure(json(
            StatusCode::CONFLICT,
            &serde_json::json!({ "files": files }),
        )),
        UploadError::TooLarge(message) => secure(text(StatusCode::PAYLOAD_TOO_LARGE, &message)),
        UploadError::NoSpace => secure(text(
            StatusCode::INSUFFICIENT_STORAGE,
            "Not enough free space for this upload.",
        )),
        UploadError::Internal(message) => {
            log::warn!("web upload failed: {message}");
            secure(text(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The upload failed.",
            ))
        }
    }
}
