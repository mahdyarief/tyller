use super::OutputQueue;

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(in crate::modules::pty) struct QueueDiagnostics {
    pub sent_bytes: u64,
    pub acknowledged_bytes: u64,
    pub pending_bytes: usize,
    pub pending_capacity: usize,
    pub in_flight_bytes: usize,
    pub in_flight_chunks: usize,
    pub reader_done: bool,
    pub closed: bool,
    pub drain_timed_out: bool,
    pub reader_failed: bool,
}

impl OutputQueue {
    pub fn diagnostics(&self) -> QueueDiagnostics {
        let state = self.lock();
        QueueDiagnostics {
            sent_bytes: state.credit.sent_bytes(),
            acknowledged_bytes: state.credit.acknowledged_bytes(),
            pending_bytes: state.pending.len(),
            pending_capacity: state.pending.capacity(),
            in_flight_bytes: state.credit.in_flight_bytes(),
            in_flight_chunks: state.credit.in_flight_chunks(),
            reader_done: state.reader_done,
            closed: self.is_closed(),
            drain_timed_out: state.drain_timed_out,
            reader_failed: state.failure.is_some(),
        }
    }
}
