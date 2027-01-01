use super::super::Reply;
use super::*;

impl Ledger {
    #[cfg(test)]
    pub(in super::super) fn ingest(
        &mut self,
        provider: &str,
        session: &str,
        worker: Option<&str>,
        sample: Sample,
    ) {
        let owner = Owner {
            worker: worker.map(str::to_string),
            ..Owner::default()
        };
        self.ingest_bound(provider, session, &owner, sample);
    }

    /// Ingest one sample together with the evidence of the leaf that owned it,
    /// so each row records where its tokens came from.
    pub(in super::super) fn ingest_bound(
        &mut self,
        provider: &str,
        session: &str,
        by: &Owner,
        sample: Sample,
    ) {
        if let Some(before) = self.pruned_before {
            if sample.at <= before {
                return;
            }
        }
        let owner = owner_key(provider, session);
        let enabled = matches!(self.enabled_since, Some(since) if sample.at >= since);
        let owns = self.inside_window(&owner, sample.at);
        if enabled && !owns && self.unknown_past(&owner, sample.at) {
            self.gaps.insert(Gap::Past);
        }
        let active = enabled && owns;
        let has_key = !sample.key.is_empty();
        if active && has_key {
            if let Some(at) = self.seen.get(&sample.key).copied() {
                self.complete_row(provider, session, at, &sample);
                return;
            }
        }
        let mut input = sample.input;
        let mut output = sample.output;
        let mut cache_read = sample.cache_read;
        let mut cache_write = sample.cache_write;
        let mut cost = sample.cost_micros;
        if sample.cumulative {
            let key = format!("{provider}\u{0}{session}");
            let prev = self.baselines.get(&key).cloned();
            if let Some(base) = &prev {
                if sample.at < base.at {
                    return;
                }
            }
            let total = |b: &Baseline| b.input + b.output + b.cache_read + b.cache_write;
            let now_total = sample.input + sample.output + sample.cache_read + sample.cache_write;
            match &prev {
                Some(base) if now_total >= total(base) => {
                    let before = if base.writes_apart {
                        input = sample.input.saturating_sub(base.input);
                        base.cache_write
                    } else {
                        // Writes so far are unknown: leave them in this one input.
                        input = (sample.input + sample.cache_write).saturating_sub(base.input);
                        sample.cache_write
                    };
                    output = sample.output.saturating_sub(base.output);
                    cache_read = sample.cache_read.saturating_sub(base.cache_read);
                    cache_write = sample.cache_write.saturating_sub(before);
                    cost = match (sample.cost_micros, base.cost_micros) {
                        (Some(cur), Some(before)) => Some(cur.saturating_sub(before)),
                        _ => None,
                    };
                }
                // The first total, or a counter that began again. The request's
                // own tokens count, unless the window's real start is unknown.
                _ => {
                    let known = prev.is_some() || !self.start_unknown(&owner);
                    [input, output, cache_read, cache_write] =
                        sample.last.filter(|_| known).unwrap_or_default();
                    cost = None;
                }
            }
            let cost_base = match (
                sample.cost_micros,
                prev.as_ref().and_then(|b| b.cost_micros),
            ) {
                (Some(cur), _) => Some(cur),
                (None, before) => before,
            };
            self.baselines.insert(
                key,
                Baseline {
                    at: sample.at,
                    input: sample.input,
                    output: sample.output,
                    cache_read: sample.cache_read,
                    cache_write: sample.cache_write,
                    cost_micros: cost_base,
                    writes_apart: true,
                },
            );
        }

        if !active {
            return;
        }
        if has_key {
            self.seen.insert(sample.key, sample.at);
        }
        let nonzero = input != 0
            || output != 0
            || cache_read != 0
            || cache_write != 0
            || cost.unwrap_or(0) != 0;
        if nonzero {
            self.rows.push(Row {
                at: sample.at,
                provider: provider.to_string(),
                session: session.to_string(),
                worker: by.worker.clone(),
                worker_name: by.worker_name.clone(),
                host: by.host.clone(),
                pane: by.pane.clone(),
                model: sample.model,
                input,
                output,
                cache_read,
                cache_write,
                cache_write_1h: sample.cache_write_1h,
                cost_micros: cost,
                whole_reply: false,
            });
        }
    }

    /// Returns whether the reply is new and falls in the recorded time.
    pub(in super::super) fn ingest_reply(&mut self, key: String, r: &Reply, now: u64) -> bool {
        let recorded = self.enabled_since.is_some_and(|since| r.at >= since)
            && r.at >= now.saturating_sub(RETENTION_MS)
            && self.pruned_before.is_none_or(|before| r.at > before);
        if !recorded || self.seen.contains_key(&key) {
            return false;
        }
        self.seen.insert(key, r.at);
        self.rows.push(Row {
            at: r.at,
            provider: r.provider.clone(),
            session: format!("coordinator:{}", r.provider),
            worker: Some("coordinator".into()),
            worker_name: Some("Coordinator".into()),
            model: r.model.clone(),
            input: r.input,
            output: r.output,
            cache_read: r.cache_read,
            cache_write: r.cache_write,
            whole_reply: true,
            ..Row::default()
        });
        true
    }

    /// Claude writes one line per part of a message, each with the usage so
    /// far: the largest output is the billed one.
    fn complete_row(&mut self, provider: &str, session: &str, at: u64, sample: &Sample) {
        let row = self
            .rows
            .iter_mut()
            .rev()
            .find(|r| r.at == at && r.session == session && r.provider == provider);
        if let Some(row) = row.filter(|_| !sample.cumulative) {
            if row.model == sample.model && sample.output > row.output {
                row.output = sample.output;
            }
        }
    }
}
