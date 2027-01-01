//! Ephemeral counters for one prompt. Only the final numeric snapshot is journalled.
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReplyStats {
    pub output: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<u32>,
    /// Everything the provider counted: input, cache reads and writes, output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_ms: Option<u32>,
}

impl ReplyStats {
    /// Input, output, cache read and cache write as the usage ledger counts them:
    /// input is what is left without the cache. Together they are the total.
    pub(super) fn split(&self) -> [u64; 4] {
        let [output, input, cached] = [
            self.output,
            self.input.unwrap_or(0),
            self.cached.unwrap_or(0),
        ]
        .map(u64::from);
        // Codex counts the cache inside its input, Claude beside it.
        let beside = if cached > input { cached } else { 0 };
        let prompt = self
            .total
            .map_or(input + beside, |total| u64::from(total) - output);
        let read = cached.min(prompt);
        let fresh = match self.input {
            Some(_) if input + read <= prompt => input,
            _ => prompt - read,
        };
        [fresh, output, read, prompt - read - fresh]
    }

    pub(super) fn valid(&self) -> bool {
        (1..=100_000_000).contains(&self.output)
            && self.input.is_none_or(|n| n <= 1_000_000_000)
            && self.cached.is_none_or(|n| n <= 1_000_000_000)
            && self
                .total
                .is_none_or(|n| (self.output..=2_000_000_000).contains(&n))
            && self.model_ms.is_none_or(|n| n <= 86_400_000)
    }
}

#[cfg(unix)]
pub(super) use native::Meter;
#[cfg(unix)]
mod native {
    use super::ReplyStats;
    use serde_json::Value;
    use std::time::{Duration, Instant};

    fn number(v: &Value) -> Option<u32> {
        v.as_u64()?.try_into().ok()
    }

    #[derive(Default)]
    pub(crate) struct Meter {
        totals: Option<ReplyStats>,
        calls: std::collections::HashMap<String, ReplyStats>,
        api_ms: Option<u32>,
        started: Option<Instant>,
        elapsed: Duration,
        tools: usize,
        incomplete: bool,
    }

    impl Meter {
        pub fn snapshot(&self) -> Option<ReplyStats> {
            let mut stats = self.totals.or_else(|| {
                self.calls.values().copied().reduce(|a, b| ReplyStats {
                    output: a.output.saturating_add(b.output),
                    input: a.input.zip(b.input).map(|(a, b)| a.saturating_add(b)),
                    cached: a.cached.zip(b.cached).map(|(a, b)| a.saturating_add(b)),
                    total: a.total.zip(b.total).map(|(a, b)| a.saturating_add(b)),
                    model_ms: None,
                })
            })?;
            stats.model_ms = self.api_ms;
            if stats.model_ms.is_none()
                && !self.incomplete
                && (self.started.is_some() || !self.elapsed.is_zero())
            {
                stats.model_ms = (self.elapsed
                    + self
                        .started
                        .filter(|_| self.tools == 0)
                        .map_or(Duration::ZERO, |t| t.elapsed()))
                .as_millis()
                .try_into()
                .ok();
            }
            stats.valid().then_some(stats)
        }

        pub fn total(&mut self, usage: &Value) {
            // Both Codex and ACP open a fresh thread/session for this prompt.
            // 'last' overlaps 'total'. Context occupancy ('used') isn't output.
            if let Some(output) = number(&usage["outputTokens"]) {
                let input = number(&usage["inputTokens"]);
                let total = number(&usage["totalTokens"]);
                // Some peers count thinking apart from output. Their own total
                // tells which, so thinking is never counted twice.
                let count = |key: &str| usage[key].as_u64().unwrap_or(0);
                let thought = number(&usage["thoughtTokens"]).unwrap_or(0);
                let sum = u64::from(output) + u64::from(thought) + count("inputTokens");
                let cache = count("cachedReadTokens").saturating_add(count("cachedWriteTokens"));
                let apart = total
                    .map(u64::from)
                    .is_some_and(|t| t == sum || t == sum.saturating_add(cache));
                self.totals = Some(ReplyStats {
                    output: output.saturating_add(if apart { thought } else { 0 }),
                    input,
                    cached: number(&usage["cachedInputTokens"])
                        .or_else(|| number(&usage["cachedReadTokens"])),
                    total,
                    model_ms: None,
                });
            }
        }

        fn claude_usage(usage: &Value) -> Option<ReplyStats> {
            let output = number(&usage["output_tokens"])?;
            let input = number(&usage["input_tokens"]);
            let cached = number(&usage["cache_read_input_tokens"]);
            // Here input leaves out what was read from or written to the cache.
            let written = number(&usage["cache_creation_input_tokens"]);
            let stats = ReplyStats {
                output,
                input,
                cached,
                total: input.map(|n| {
                    n.saturating_add(output)
                        .saturating_add(cached.unwrap_or(0))
                        .saturating_add(written.unwrap_or(0))
                }),
                model_ms: None,
            };
            stats.valid().then_some(stats)
        }

        // OpenClaude can return a zero aggregate. A message can be re-emitted
        // once per content block, with updated counts for the same model call.
        pub fn assistant(&mut self, message: &Value) {
            if let Some(stats) = Self::claude_usage(&message["usage"]) {
                let id = message["id"].as_str().unwrap_or_default();
                if id.len() <= 256 && self.calls.len() < 1024 {
                    self.calls.insert(id.into(), stats);
                }
            }
        }

        pub fn result(&mut self, result: &Value) {
            self.api_ms = number(&result["duration_api_ms"]).filter(|n| *n > 0);
            self.totals = Self::claude_usage(&result["usage"]);
        }

        pub fn codex_item(&mut self, item: &Value, done: bool) {
            if matches!(
                item["type"].as_str(),
                Some(
                    "commandExecution"
                        | "fileChange"
                        | "mcpToolCall"
                        | "dynamicToolCall"
                        | "collabAgentToolCall"
                        | "webSearch"
                        | "imageView"
                        | "imageGeneration"
                        | "codeMode"
                )
            ) {
                self.tool(done);
            }
        }

        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        pub fn acp(&mut self, frame: &Value) {
            match frame["sessionUpdate"].as_str() {
                Some("usage_update") => {
                    self.total(frame);
                    self.total(&frame["usage"]);
                }
                Some("tool_call" | "tool_call_update") => {
                    if matches!(frame["status"].as_str(), Some("completed" | "failed")) {
                        self.tool(true);
                    } else if frame["sessionUpdate"] == "tool_call" {
                        self.tool(false);
                    }
                }
                _ => (),
            }
        }

        pub fn start(&mut self) {
            self.started = Some(Instant::now());
        }

        fn tool(&mut self, done: bool) {
            self.tool_at(done, Instant::now());
        }

        fn tool_at(&mut self, done: bool, now: Instant) {
            if done {
                if self.tools == 0 {
                    self.incomplete = true;
                } else {
                    self.tools -= 1;
                    if self.tools == 0 {
                        self.started = Some(now);
                    }
                }
            } else {
                if self.tools == 0 {
                    self.pause(now);
                }
                self.tools += 1;
            }
        }

        fn pause(&mut self, now: Instant) {
            if let Some(start) = self.started {
                self.elapsed += now.duration_since(start);
            } else {
                self.incomplete = true;
            }
        }

        pub fn finish(&mut self) {
            if self.tools == 0 {
                self.pause(Instant::now());
                self.started = None;
            } else {
                self.incomplete = true;
            }
        }
    }

    #[test]
    fn model_clock_omits_overlapping_tools_and_their_approval_wait() {
        let t = Instant::now();
        let mut m = Meter {
            started: Some(t),
            ..Default::default()
        };
        let at = |n| t + Duration::from_secs(n);
        m.tool_at(false, at(1));
        m.tool_at(false, at(3));
        m.tool_at(true, at(10));
        m.tool_at(true, at(11));
        m.pause(at(13));
        assert_eq!(m.elapsed, Duration::from_secs(3));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_split_adds_up_to_the_total_of_the_header() {
        let stats = |output, input, cached, total| ReplyStats {
            output,
            input,
            cached,
            total,
            model_ms: None,
        };
        for (stats, split) in [
            // Codex: the cache is part of the input.
            (
                stats(300, Some(86_000), Some(80_000), Some(86_300)),
                [6000, 300, 80_000, 0],
            ),
            // Claude: input 5, read 10 and written 3 stand beside each other.
            (stats(12, Some(5), Some(10), Some(30)), [5, 12, 10, 3]),
            (stats(12, None, None, Some(30)), [18, 12, 0, 0]),
            (stats(12, Some(20), Some(5), None), [15, 12, 5, 0]),
            (stats(12, Some(5), Some(20), None), [5, 12, 20, 0]),
            (stats(12, None, None, None), [0, 12, 0, 0]),
        ] {
            assert_eq!(stats.split(), split, "{stats:?}");
        }
    }

    #[test]
    fn codex_thread_totals_replace_prior_calls_and_repeated_frames() {
        let mut m = Meter::default();
        for n in [4, 12, 12] {
            m.total(&json!({"outputTokens":n,"inputTokens":20,"cachedInputTokens":7,"totalTokens":20+n}));
        }
        assert_eq!(
            m.snapshot(),
            Some(ReplyStats {
                output: 12,
                input: Some(20),
                cached: Some(7),
                total: Some(32),
                model_ms: None
            })
        );
    }

    #[test]
    fn claude_and_openclaude_use_aggregate_result_only() {
        let mut m = Meter::default();
        m.result(&json!({"message":{"usage":{"output_tokens":4}}}));
        assert!(m.snapshot().is_none());
        for _ in 0..2 {
            m.result(&json!({"duration_api_ms":3000,"usage":{"output_tokens":12,"input_tokens":5,"cache_read_input_tokens":10,"cache_creation_input_tokens":3}}));
        }
        assert_eq!(
            m.snapshot(),
            Some(ReplyStats {
                output: 12,
                input: Some(5),
                cached: Some(10),
                total: Some(30),
                model_ms: Some(3000)
            })
        );
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn acp_context_is_not_output_and_prompt_usage_supersedes_updates() {
        let mut m = Meter::default();
        m.acp(&json!({"sessionUpdate":"usage_update","used":4000,"size":200000}));
        assert!(m.snapshot().is_none());
        for n in [4, 10, 10] {
            m.acp(&json!({"sessionUpdate":"usage_update","usage":{"outputTokens":n}}));
        }
        assert_eq!(m.snapshot().unwrap().output, 10);
        m.total(&json!({"outputTokens":12,"inputTokens":20,"cachedReadTokens":5}));
        assert_eq!(m.snapshot().unwrap().output, 12);
        assert_eq!(m.snapshot().unwrap().cached, Some(5));
    }

    #[test]
    fn openclaude_replaces_blocks_and_sums_distinct_calls_when_result_is_zero() {
        let mut m = Meter::default();
        for (id, n) in [("a", 2), ("a", 7), ("b", 4)] {
            m.assistant(&json!({"id":id,"usage":{"output_tokens":n,"input_tokens":10}}));
        }
        m.result(&json!({"usage":{"output_tokens":0}}));
        assert_eq!(m.snapshot().unwrap().output, 11);
        assert_eq!(m.snapshot().unwrap().input, Some(20));
        assert_eq!(m.snapshot().unwrap().total, Some(31));
        m.result(&json!({"usage":{"output_tokens":14}}));
        assert_eq!(m.snapshot().unwrap().output, 14);
    }

    #[test]
    fn thinking_counts_once_whether_or_not_output_includes_it() {
        for (total, output) in [(100, 30), (160, 30), (90, 20), (150, 20)] {
            let mut m = Meter::default();
            m.total(
                &json!({"inputTokens":70,"outputTokens":20,"thoughtTokens":10,
                "cachedReadTokens":50,"cachedWriteTokens":10,"totalTokens":total}),
            );
            let stats = m.snapshot().unwrap();
            assert_eq!((stats.output, stats.total), (output, Some(total)));
        }
    }

    #[test]
    fn ignores_zero_and_absurd_counters() {
        for n in [
            json!(0),
            json!(-1),
            json!(1.2),
            json!(100_000_001),
            json!(u64::MAX),
        ] {
            let mut m = Meter::default();
            m.total(&json!({"outputTokens":n}));
            assert!(m.snapshot().is_none());
        }
    }

    #[test]
    fn legacy_end_is_unchanged_and_stats_are_only_numbers() {
        use super::super::ChatItem;
        let old = json!({"kind":"turn","state":"completed","reason":null});
        let item = serde_json::from_value::<ChatItem>(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(item).unwrap(), old);
        let mut new = old;
        new["stats"] = json!({"output":15});
        let item = serde_json::from_value::<ChatItem>(new.clone()).unwrap();
        assert_eq!(serde_json::to_value(item).unwrap(), new);
    }
}
