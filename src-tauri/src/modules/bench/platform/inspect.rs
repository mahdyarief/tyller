use super::*;


pub(super) async fn snapshot(window: &WebviewWindow) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let app = window.app_handle().clone();
    window
        .with_webview(move |platform| {
            let web = unsafe { &*platform.inner().cast::<AnyObject>() };
            let frame = frame(&app);
            let scale: f64 = unsafe { msg_send![ns_window(&app), backingScaleFactor] };
            let visible: bool = unsafe { msg_send![ns_window(&app), isVisible] };
            let miniaturized: bool = unsafe { msg_send![ns_window(&app), isMiniaturized] };
            let value = json!({
                "hostPid": std::process::id(),
                "webContentPid": process_id!(web, _webProcessIdentifier),
                "gpuPid": process_id!(web, _gpuProcessIdentifier),
                "networkingPid": process_id!(web, _networkProcessIdentifier),
                "windowVisible": visible,
                "occlusionVisible": !is_occluded(&app),
                "key": is_key(&app),
                "appActive": app_active(),
                "miniaturized": miniaturized,
                "scale": scale,
                "frame": [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height],
            });
            let _ = tx.send(value);
        })
        .map_err(|error| format!("with_webview: {error}"))?;
    rx.await.map_err(|error| format!("snapshot: {error}"))
}

/// One mirrored layer, depth first. Only what decides memory and compositing cost.
fn describe_layers(
    layer: &AnyObject,
    depth: u32,
    out: &mut Vec<Value>,
    totals: &mut LayerTotals,
) {
    let bounds: NSRect = unsafe { msg_send![layer, bounds] };
    let scale: f64 = unsafe { msg_send![layer, contentsScale] };
    let contents: Option<Retained<AnyObject>> = unsafe { msg_send![layer, contents] };
    let hidden: bool = unsafe { msg_send![layer, isHidden] };
    let opacity: f32 = unsafe { msg_send![layer, opacity] };
    let clips: bool = unsafe { msg_send![layer, masksToBounds] };
    let radius: f64 = unsafe { msg_send![layer, cornerRadius] };
    let mask: Option<Retained<AnyObject>> = unsafe { msg_send![layer, mask] };
    let name: Option<Retained<AnyObject>> = unsafe { msg_send![layer, name] };
    let name = name
        .map(|name| {
            let text: *const std::ffi::c_char = unsafe { msg_send![&*name, UTF8String] };
            if text.is_null() {
                String::new()
            } else {
                unsafe { std::ffi::CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned()
            }
        })
        .unwrap_or_default();
    let class = layer.class().name().to_string_lossy().into_owned();
    let pixels = if contents.is_some() && !hidden {
        bounds.size.width * bounds.size.height * scale * scale
    } else {
        0.0
    };
    totals.count += 1;
    if contents.is_some() {
        totals.with_contents += 1;
        totals.backing_pixels += pixels;
    }
    if mask.is_some() {
        totals.masks += 1;
    }
    if clips {
        totals.clips += 1;
    }
    if hidden {
        totals.hidden += 1;
    }
    // Backing stores are 4 bytes a pixel (BGRA, or 8 for wide colour).
    if out.len() < 600 {
        out.push(json!({
            "depth": depth,
            "class": class,
            "name": name,
            "size": [bounds.size.width.round(), bounds.size.height.round()],
            "scale": scale,
            "contents": contents.is_some(),
            "hidden": hidden,
            "opacity": opacity,
            "clips": clips,
            "radius": radius,
            "mask": mask.is_some(),
            "backingMiB": (pixels * 4.0 / 1_048_576.0 * 1000.0).round() / 1000.0,
        }));
    }
    let subs: Option<Retained<AnyObject>> = unsafe { msg_send![layer, sublayers] };
    if let Some(subs) = subs {
        let count: usize = unsafe { msg_send![&*subs, count] };
        for index in 0..count {
            let child: Retained<AnyObject> = unsafe { msg_send![&*subs, objectAtIndex: index] };
            describe_layers(&child, depth + 1, out, totals);
        }
    }
}

#[derive(Default)]
struct LayerTotals {
    count: u32,
    with_contents: u32,
    masks: u32,
    clips: u32,
    hidden: u32,
    backing_pixels: f64,
}

pub(super) async fn layers(window: &WebviewWindow) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |platform| {
            let web = unsafe { &*platform.inner().cast::<AnyObject>() };
            let root: Option<Retained<AnyObject>> = unsafe { msg_send![web, layer] };
            let mut list = Vec::new();
            let mut totals = LayerTotals::default();
            if let Some(root) = root {
                describe_layers(&root, 0, &mut list, &mut totals);
            }
            let _ = tx.send(json!({
                "count": totals.count,
                "withContents": totals.with_contents,
                "masks": totals.masks,
                "clips": totals.clips,
                "hidden": totals.hidden,
                "backingMiB": (totals.backing_pixels * 4.0 / 1_048_576.0 * 10.0).round() / 10.0,
                "layers": list,
            }));
        })
        .map_err(|error| format!("with_webview: {error}"))?;
    rx.await.map_err(|error| format!("layers: {error}"))
}

pub(super) async fn gc(window: &WebviewWindow) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |platform| {
            let web = unsafe { &*platform.inner().cast::<AnyObject>() };
            let configuration: Retained<AnyObject> = unsafe { msg_send![web, configuration] };
            let pool: Retained<AnyObject> = unsafe { msg_send![&*configuration, processPool] };
            let responds: bool = unsafe {
                msg_send![&*pool, respondsToSelector: objc2::sel!(_garbageCollectJavaScriptObjectsForTesting)]
            };
            if responds {
                send_plain!(&*pool, _garbageCollectJavaScriptObjectsForTesting);
            }
            let _ = tx.send(json!({"ok": responds}));
        })
        .map_err(|error| format!("with_webview: {error}"))?;
    rx.await.map_err(|error| format!("gc: {error}"))
}
