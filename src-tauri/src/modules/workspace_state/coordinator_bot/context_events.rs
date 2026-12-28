//! Only counts and category labels cross the adapter boundary. Correlation keys die with the stream.
use serde::{Deserialize, Serialize};
use specta::Type;

const MAX: u32 = 1_000_000_000;
const LIMIT: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ContextWindow {
    pub used: u32,
    pub size: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<ContextCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ContextCategory {
    pub name: String,
    pub tokens: u32,
    #[serde(default, rename = "isDeferred")]
    pub deferred: bool,
}

const CATEGORY_LIMIT: usize = 32;

impl ContextCategory {
    fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.len() <= 64
            && self
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || " ()_-".contains(c))
            && self.tokens <= MAX
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ContextCompaction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u32>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<ContextWindow>,
    pub compactions: Vec<ContextCompaction>,
}

impl TurnContext {
    pub(super) fn valid_end(
        state: super::TurnState,
        stats: Option<super::ReplyStats>,
        context: Option<&Self>,
    ) -> bool {
        use super::TurnState::*;
        (stats.is_none() && context.is_none())
            || (matches!(state, Completed | Failed | Cancelled | Uncertain)
                && stats.is_none_or(|s| s.valid())
                && context.is_none_or(Self::valid))
    }

    fn valid(&self) -> bool {
        self.window.as_ref().is_none_or(|w| {
            w.used > 0
                && w.used <= w.size
                && w.size <= MAX
                && w.categories.len() <= CATEGORY_LIMIT
                && w.categories.iter().all(ContextCategory::valid)
        }) && self.compactions.len() <= LIMIT
            && self.compactions.iter().all(|c| {
                [c.before, c.after]
                    .into_iter()
                    .flatten()
                    .all(|n| (1..=MAX).contains(&n))
            })
    }
}

#[cfg(unix)]
pub(super) use native::Tracker;

#[cfg(unix)]
mod native {
    use super::*;
    use serde_json::Value;

    fn count(v: &Value) -> Option<u32> {
        v.as_u64()
            .filter(|n| (1..=u64::from(MAX)).contains(n))
            .map(|n| n as u32)
    }

    #[derive(Default)]
    pub(crate) struct Tracker {
        facts: TurnContext,
        seen: Vec<String>,
        last: Option<u32>,
        spent: Option<u64>,
        running: Option<ContextCompaction>,
        after_size: Option<u32>,
        legacy: bool,
        main_model: Option<String>,
        claude_size: Option<u32>,
        message_id: Option<String>,
    }

    impl Tracker {
        pub fn facts(&self) -> Option<&TurnContext> {
            (self.facts.window.is_some() || !self.facts.compactions.is_empty())
                .then_some(&self.facts)
        }

        fn measure(&mut self, used: Option<u32>, size: Option<u32>) {
            self.last = used;
            self.facts.window =
                used.zip(size)
                    .filter(|(u, s)| u <= s)
                    .map(|(used, size)| ContextWindow {
                        used,
                        size,
                        categories: vec![],
                    });
        }

        fn compact(&mut self, id: &Value, counts: ContextCompaction) {
            let key = id.as_str().unwrap_or_default();
            if key.len() > 256 || self.seen.len() >= LIMIT || self.seen.iter().any(|k| k == key) {
                return;
            }
            self.seen.push(key.into());
            self.facts.compactions.push(counts);
            self.message_id = None;
            self.measure(None, None);
        }

        pub fn codex_usage(&mut self, usage: &Value) {
            let used = count(&usage["last"]["totalTokens"]);
            let spent = usage["total"]["totalTokens"].as_u64();
            if let Some(c) = &mut self.running {
                // A summarization call can itself spend tokens. Its context isn't the result.
                c.after = used.filter(|_| spent.is_some() && spent == self.spent);
                self.after_size = count(&usage["modelContextWindow"]);
                self.facts.window = None;
            } else {
                self.measure(used, count(&usage["modelContextWindow"]));
            }
            self.spent = spent;
        }

        pub fn codex_item(&mut self, item: &Value, done: bool) {
            if item["status"] == "failed" || item["status"] == "cancelled" {
                self.running = None;
                return;
            }
            if !done {
                self.legacy = false;
                self.after_size = None;
                self.running = Some(ContextCompaction {
                    before: self.last,
                    after: None,
                });
                return;
            }
            if self.legacy {
                self.legacy = false;
                if let Some(id) = item["id"].as_str().filter(|s| s.len() <= 256) {
                    self.seen[0] = id.into();
                }
                return;
            }
            let counts = self.running.take().unwrap_or(ContextCompaction {
                before: None,
                after: None,
            });
            let after = counts.after;
            self.compact(&item["id"], counts);
            if after.is_some() {
                self.measure(after, self.after_size);
            }
        }

        pub fn codex_legacy(&mut self) {
            if self.seen.is_empty() {
                self.codex_item(&Value::Null, true);
                self.legacy = true;
            }
        }

        pub fn claude_boundary(&mut self, frame: &Value) {
            if frame["compact_result"] == "failed" {
                return;
            }
            let meta = &frame["compact_metadata"];
            self.compact(
                &frame["uuid"],
                ContextCompaction {
                    before: count(&meta["pre_tokens"]),
                    after: count(&meta["post_tokens"]),
                },
            );
        }

        pub fn claude_message(&mut self, message: &Value) {
            let u = &message["usage"];
            let tokens = || {
                if u["is_estimated"] == true {
                    return None;
                }
                let mut n = u["input_tokens"].as_u64()?;
                for k in ["cache_creation_input_tokens", "cache_read_input_tokens"] {
                    if let Some(v) = u.get(k) {
                        n = n.checked_add(v.as_u64()?)?;
                    }
                }
                (n > 0 && n <= u64::from(MAX)).then_some(n as u32)
            };
            self.main_model = message["model"]
                .as_str()
                .filter(|m| !m.is_empty() && m.len() <= 256)
                .map(str::to_owned);
            let used = tokens();
            let id = message["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256);
            let repeated = id.is_some() && id == self.message_id.as_deref();
            self.message_id = id.map(str::to_owned);
            let Some(size) = self.claude_size else {
                self.last = used;
                return;
            };
            // Claude can finalize several blocks for the same input. Its reported
            // total may differ from the message count even without new input.
            if !repeated && used != self.last && used.is_some_and(|n| n <= size) {
                self.measure(used, Some(size));
            }
        }

        pub fn claude_usage(&mut self, body: &Value) {
            let Some(used) = count(&body["totalTokens"]) else {
                return;
            };
            let Some(size) = count(&body["rawMaxTokens"]).or_else(|| count(&body["maxTokens"]))
            else {
                return;
            };
            if used > size {
                return;
            }
            let categories = body["categories"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| ContextCategory::deserialize(row).ok())
                .filter(ContextCategory::valid)
                .take(CATEGORY_LIMIT)
                .collect();
            self.claude_size = Some(size);
            self.facts.window = Some(ContextWindow {
                used,
                size,
                categories,
            });
        }

        pub fn claude_result(&mut self, frame: &Value) {
            if self.claude_size.is_some() {
                return;
            }
            // OpenClaude lists the model under its provider: "nm/model" for "model".
            let window = self.main_model.as_ref().and_then(|model| {
                let models = frame["modelUsage"].as_object()?;
                let entry = models.get(model).or_else(|| {
                    let named = |key: &str| {
                        key.strip_suffix(model.as_str())
                            .is_some_and(|provider| provider.ends_with('/'))
                    };
                    models.iter().find(|(key, _)| named(key)).map(|(_, m)| m)
                })?;
                count(&entry["contextWindow"])
            });
            self.measure(self.last, window);
        }

        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        pub fn acp(&mut self, frame: &Value) {
            match frame["sessionUpdate"].as_str() {
                Some("usage_update") => self.measure(count(&frame["used"]), count(&frame["size"])),
                Some("compaction_update") if frame["status"] == "completed" => self.compact(
                    &frame["compactionId"],
                    ContextCompaction {
                        before: None,
                        after: None,
                    },
                ),
                _ => (),
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_distinguishes_spend_from_context_and_collapses_replay() {
        let usage = |n, spent| json!({"last":{"totalTokens":n},"total":{"totalTokens":spent},"modelContextWindow":400000});
        let mut t = Tracker::default();
        let item = json!({"id":"private-key"});
        t.codex_usage(&usage(367800, 500000));
        assert_eq!(t.facts().unwrap().window.as_ref().unwrap().used, 367800);
        t.codex_item(&item, false);
        t.codex_usage(&usage(370000, 600000));
        t.codex_usage(&usage(24400, 600000));
        t.codex_legacy();
        t.codex_item(&item, true);
        t.codex_item(&item, true);
        let f = t.facts().unwrap();
        assert_eq!(
            f.compactions,
            [ContextCompaction {
                before: Some(367800),
                after: Some(24400)
            }]
        );
        assert_eq!(f.window.as_ref().unwrap().used, 24400);
        assert!(!serde_json::to_string(f).unwrap().contains("private-key"));
        t.codex_item(&json!({"id":"next"}), false);
        t.codex_usage(&usage(28000, 610000));
        t.codex_item(&json!({"id":"next"}), true);
        assert_eq!(t.facts().unwrap().compactions[1].after, None);
        assert_eq!(t.facts().unwrap().window, None);
    }

    #[test]
    fn claude_matches_one_main_request_and_refuses_estimates() {
        let mut t = Tracker::default();
        let mut message = json!({"model":"a","usage":{"input_tokens":20,"cache_read_input_tokens":5,"cache_creation_input_tokens":10,"output_tokens":90}});
        let result = json!({"modelUsage":{"a":{"contextWindow":200},"b":{"contextWindow":500}}});
        t.claude_message(&message);
        t.claude_result(&json!({"modelUsage":{"b":{"contextWindow":500}}}));
        assert!(t.facts().is_none());
        t.claude_result(&result);
        assert_eq!(
            t.facts().unwrap().window,
            Some(ContextWindow {
                used: 35,
                size: 200,
                categories: vec![]
            })
        );
        t.claude_message(&message);
        t.claude_result(&json!({"modelUsage":{"nm/a":{"contextWindow":500}}}));
        assert_eq!(t.facts().unwrap().window.as_ref().unwrap().size, 500);
        message["usage"]["is_estimated"] = json!(true);
        t.claude_message(&message);
        t.claude_result(&result);
        assert!(t.facts().is_none());
        t.claude_boundary(&json!({"compact_result":"failed"}));
        assert!(t.facts().is_none());
        for _ in 0..2 {
            t.claude_boundary(&json!({"uuid":"key","compact_metadata":{"pre_tokens":300}}));
        }
        assert_eq!(
            t.facts().unwrap().compactions,
            [ContextCompaction {
                before: Some(300),
                after: None
            }]
        );
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn acp_needs_both_counts_and_explicit_confirmation() {
        let mut t = Tracker::default();
        for n in [0, 500000, 105000] {
            t.acp(&json!({"sessionUpdate":"usage_update","used":n,"size":400000}));
            assert_eq!(t.facts().is_some(), n == 105000);
        }
        t.acp(&json!({"sessionUpdate":"usage_update","used":500}));
        for status in ["in_progress", "failed", "cancelled"] {
            t.acp(&json!({"sessionUpdate":"compaction_update","status":status}));
            assert!(t.facts().is_none());
        }
        for _ in 0..2 {
            t.acp(&json!({"sessionUpdate":"compaction_update","status":"completed","compactionId":"key","summary":"private"}));
        }
        let f = t.facts().unwrap();
        assert_eq!(
            serde_json::to_value(f).unwrap(),
            json!({"compactions":[{}]})
        );
    }
}
