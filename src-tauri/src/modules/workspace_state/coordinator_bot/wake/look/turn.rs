//! One model turn without tools, next to the chat and never part of it.
use super::*;
use engine::{EngineEvent as Event, Outcome};

const TIMEOUT: Duration = Duration::from_secs(120);

fn start(app: &AppHandle, t: &Ticket) -> Result<Box<dyn Stream>, String> {
    let entry = t.engine.entry().ok_or(STALE)?;
    // Never the Full launcher, and no bridge, so no Tyller tool can be reached.
    (entry.adapter)(Start {
        app: Some(app.clone()),
        key: t.key.clone(),
        model: t.model.clone(),
        context: t.rules.into(),
        input: t.data.as_str().into(),
        resume: None,
        bridge: None,
    })
}

fn reason(code: &str) -> &'static str {
    match code {
        "quota_exhausted" => "Quota exhausted",
        "login_required" => "Login required",
        "model_unavailable" => "The model is not available",
        _ => "The agent stopped with an error",
    }
}

fn read(
    slot: &Slot,
    host: &dyn Host,
    t: &Ticket,
    s: &mut dyn Stream,
) -> Result<String, &'static str> {
    let deadline = Instant::now() + TIMEOUT;
    let mut reply = String::new();
    loop {
        let live = !crate::modules::workspace_state::session_ending()
            && slot
                .lock()
                .is_ok_and(|g| g.as_ref().is_some_and(|w| w.look_live(host, t)));
        if !live {
            return Err("Stopped");
        }
        if Instant::now() > deadline {
            return Err("It took too long");
        }
        match s.next(Duration::from_millis(250)) {
            Ok(Some(Event::FinalText { text, .. })) if text.len() <= REPLY_BYTES => reply = text,
            Ok(Some(Event::FinalText { .. })) => return Err("The answer was too long"),
            Ok(Some(Event::Tool(_) | Event::Activity("tool"))) => {
                return Err("The agent tried to use a tool")
            }
            Ok(Some(Event::Ended(Outcome::Completed))) => return Ok(reply),
            Ok(Some(Event::Ended(Outcome::Failed(code)))) | Err(code) => return Err(reason(&code)),
            Ok(Some(Event::Ended(_))) => return Err("The agent stopped with an error"),
            Ok(_) => (),
        }
    }
}

impl Look {
    pub(in super::super) fn forget(&mut self, words: &memory::Words) {
        words.clean(&mut self.focus);
        if let Some(last) = &mut self.last {
            words.clean(&mut last.text);
        }
        for Offer { offer, .. } in &mut self.offers {
            for text in [&mut offer.title, &mut offer.why, &mut offer.request] {
                words.clean(text);
            }
        }
    }
}

pub(super) fn run(
    slot: &Slot,
    host: &dyn Host,
    t: &Ticket,
    stream: Result<Box<dyn Stream>, String>,
) {
    let reply = match stream {
        Err(code) => Err(reason(&code)),
        Ok(mut s) => {
            let reply = read(slot, host, t, &mut *s);
            if reply.is_err() {
                let _ = s.cancel();
            }
            let _ = s.end(Duration::from_millis(400));
            reply
        }
    };
    let Ok(mut guard) = slot.lock() else { return };
    let Some(w) = guard.as_mut() else { return };
    let saved = match &t.tidy {
        Some(plan) => w.tidy_settle(host, t, plan, reply),
        None => w.look_settle(host, t, reply),
    };
    if saved.is_err() {
        log::warn!("Could not save the result of a {}", t.id);
    }
    let change = w.refresh().unwrap_or_else(|_| w.change.clone());
    let space = w.space.clone();
    drop(guard);
    host.notify(&space, &change);
}

pub(in super::super) fn launch(app: AppHandle, slot: Slot, host: Arc<dyn Host>, t: Ticket) {
    let shared = Arc::new((slot, host, t));
    let own = shared.clone();
    let work = move || run(&own.0, &*own.1, &own.2, start(&app, &own.2));
    if std::thread::Builder::new()
        .name("coordinator-look".into())
        .spawn(work)
        .is_err()
    {
        let (slot, host, t) = &*shared;
        run(slot, &**host, t, Err(String::new()));
    }
}

pub(in super::super::super::super) fn look(
    app: &AppHandle,
    c: Context,
    request: LookRequest,
) -> Result<ChatReply, String> {
    let (id, by) = (c.space.id.clone(), Principal::from(&c));
    // The usual entry opens the journal and replaces a writer of an older Space.
    super::super::super::execute(app, c, ChatAction::Snapshot {})?;
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .get(&id)
        .cloned()
        .ok_or(STALE)?;
    let host: Arc<dyn Host> = Arc::new(app.clone());
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let w = guard.as_mut().ok_or(STALE)?;
    let c = by.context(w);
    let ticket = w.look_edit(&*host, c, request)?;
    scheduler::remember(app);
    scheduler::register(&slot, w, &host, false);
    let change = w.change.clone();
    drop(guard);
    if let Some(t) = ticket {
        launch(app.clone(), slot, host, t);
    }
    Ok(ChatReply::Changed { change })
}
