//! Estimated cost for rows lacking an actual cost, limited to verified rates.
//!
//! API list prices, one row per request. An unknown model or an unknown cache
//! write duration yields no estimate instead of a guess.

use serde_json::{json, Value};

pub(super) const RATE_VERSION: &str = "v2";

/// USD micros per 1M tokens.
#[derive(Clone, Copy)]
struct Prices {
    input: u64,
    /// Cache writes kept 5 minutes and 1 hour; one price for both at OpenAI.
    write: Option<(u64, u64)>,
    read: u64,
    output: u64,
}

struct Rate {
    model: &'static str,
    prices: Prices,
    /// Prices of a request whose whole prompt is longer than this.
    above: Option<(u64, Prices)>,
}

const fn prices(input: u64, write_5m: u64, write_1h: u64, read: u64, output: u64) -> Prices {
    Prices {
        input,
        write: Some((write_5m, write_1h)),
        read,
        output,
    }
}

const fn flat(model: &'static str, prices: Prices) -> Rate {
    Rate {
        model,
        prices,
        above: None,
    }
}

const OPENAI_LONG: u64 = 272_000;

const fn openai(model: &'static str, short: [u64; 4], long: [u64; 4]) -> Rate {
    let [input, write, read, output] = short;
    let [long_input, long_write, long_read, long_output] = long;
    Rate {
        model,
        prices: prices(input, write, write, read, output),
        above: Some((
            OPENAI_LONG,
            prices(long_input, long_write, long_write, long_read, long_output),
        )),
    }
}

// Sources: platform.claude.com/docs/en/about-claude/pricing and
// developers.openai.com/api/docs/pricing, read on 2026-12-23.
const RATES: &[Rate] = &[
    flat(
        "claude-fable-5-2",
        prices(8_000_000, 10_000_000, 16_000_000, 200_000, 40_000_000),
    ),
    flat(
        "claude-fable-5-1",
        prices(10_000_000, 12_500_000, 20_000_000, 250_000, 50_000_000),
    ),
    flat(
        "claude-fable-5",
        prices(10_000_000, 12_500_000, 20_000_000, 1_000_000, 50_000_000),
    ),
    flat(
        "claude-opus-5-6",
        prices(4_000_000, 5_000_000, 8_000_000, 200_000, 20_000_000),
    ),
    flat(
        "claude-opus-5-5",
        prices(4_000_000, 5_000_000, 8_000_000, 200_000, 20_000_000),
    ),
    flat(
        "claude-opus-5",
        prices(5_000_000, 6_250_000, 10_000_000, 500_000, 25_000_000),
    ),
    flat(
        "claude-opus-4-8",
        prices(5_000_000, 6_250_000, 10_000_000, 500_000, 25_000_000),
    ),
    flat(
        "claude-opus-4-7",
        prices(5_000_000, 6_250_000, 10_000_000, 500_000, 25_000_000),
    ),
    flat(
        "claude-opus-4-6",
        prices(5_000_000, 6_250_000, 10_000_000, 500_000, 25_000_000),
    ),
    flat(
        "claude-opus-4-5",
        prices(5_000_000, 6_250_000, 10_000_000, 500_000, 25_000_000),
    ),
    flat(
        "claude-sonnet-5-6",
        prices(2_000_000, 2_500_000, 4_000_000, 100_000, 10_000_000),
    ),
    flat(
        "claude-sonnet-5-5",
        prices(2_000_000, 2_500_000, 4_000_000, 100_000, 10_000_000),
    ),
    flat(
        "claude-sonnet-5",
        prices(2_000_000, 2_500_000, 4_000_000, 200_000, 10_000_000),
    ),
    flat(
        "claude-sonnet-4-6",
        prices(3_000_000, 3_750_000, 6_000_000, 300_000, 15_000_000),
    ),
    flat(
        "claude-sonnet-4-5",
        prices(3_000_000, 3_750_000, 6_000_000, 300_000, 15_000_000),
    ),
    Rate {
        model: "claude-haiku-5-5",
        prices: prices(100_000, 125_000, 200_000, 10_000, 500_000),
        above: Some((
            100_000,
            prices(500_000, 625_000, 1_000_000, 50_000, 2_500_000),
        )),
    },
    flat(
        "claude-haiku-4-5",
        prices(1_000_000, 1_250_000, 2_000_000, 100_000, 5_000_000),
    ),
    openai(
        "gpt-6.3-astra",
        [8_000_000, 10_000_000, 400_000, 40_000_000],
        [16_000_000, 20_000_000, 800_000, 60_000_000],
    ),
    openai(
        "gpt-6.2-sol",
        [2_000_000, 2_500_000, 100_000, 10_000_000],
        [4_000_000, 5_000_000, 200_000, 15_000_000],
    ),
    openai(
        "gpt-6.1-terra",
        [1_000_000, 1_250_000, 50_000, 5_000_000],
        [2_000_000, 2_500_000, 100_000, 7_500_000],
    ),
    openai(
        "gpt-6-luna",
        [100_000, 125_000, 10_000, 500_000],
        [200_000, 250_000, 20_000, 750_000],
    ),
    flat(
        "gpt-5-codex",
        Prices {
            input: 1_250_000,
            write: None,
            read: 125_000,
            output: 10_000_000,
        },
    ),
];

/// A dated name (`-YYYYMMDD`) has the price of its base name.
fn base_name(model: &str) -> &str {
    match model.rsplit_once('-') {
        Some((base, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => model,
    }
}

/// Integer USD micros for one request, or `None` when a price is unverified.
/// `write_1h` is the part of `cache_write` kept for an hour, when known.
pub(super) fn estimate(
    model: &str,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    write_1h: Option<u64>,
) -> Option<u64> {
    let model = base_name(model);
    let rate = RATES.iter().find(|r| r.model == model)?;
    let prompt = input.saturating_add(cache_read).saturating_add(cache_write);
    let price = match rate.above {
        Some((limit, long)) if prompt > limit => long,
        _ => rate.prices,
    };
    let write = if cache_write == 0 {
        0
    } else {
        let (short, hour) = price.write?;
        let kept_1h = if short == hour {
            0
        } else {
            write_1h?.min(cache_write)
        };
        (cache_write - kept_1h) as u128 * short as u128 + kept_1h as u128 * hour as u128
    };
    // Sum first, so the result is rounded only once.
    let total = input as u128 * price.input as u128
        + output as u128 * price.output as u128
        + cache_read as u128 * price.read as u128
        + write;
    u64::try_from(total / 1_000_000).ok()
}

/// Whether the price of `prompt` tokens depends on how many requests they were.
fn depends_on_requests(model: &str, prompt: u64) -> bool {
    let rate = RATES.iter().find(|r| r.model == base_name(model));
    rate.and_then(|r| r.above.as_ref())
        .is_some_and(|(limit, _)| prompt > *limit)
}

/// Adds `estimatedCostMicros` and `rateVersion` to a serialized ledger row.
pub(super) fn annotate(row: &mut Value) {
    let Some(obj) = row.as_object_mut() else {
        return;
    };
    let field = |key: &str| obj.get(key).and_then(Value::as_u64);
    let count = |key: &str| field(key).unwrap_or(0);
    let model = obj.get("model").and_then(Value::as_str).unwrap_or("");
    let prompt = count("input") + count("cacheRead") + count("cacheWrite");
    let unclear = obj.contains_key("wholeReply") && depends_on_requests(model, prompt);
    let estimate = if field("costMicros").is_some() || unclear {
        None
    } else {
        estimate(
            model,
            count("input"),
            count("output"),
            count("cacheRead"),
            count("cacheWrite"),
            field("cacheWrite1h"),
        )
    };
    obj.insert(
        "rateVersion".to_string(),
        json!(estimate.map(|_| RATE_VERSION)),
    );
    obj.insert("estimatedCostMicros".to_string(), json!(estimate));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_rate_gives_the_cost_worked_out_by_hand() {
        // Opus 5.6: 1000 x 4 + 2000 x 20 + 50000 x 0.20 + 3000 x 5 + 1000 x 8
        // = 4000 + 40000 + 10000 + 15000 + 8000 micros.
        assert_eq!(
            estimate("claude-opus-5-6", 1000, 2000, 50_000, 4000, Some(1000)),
            Some(77_000)
        );
        // Haiku 5.5 at 100,000 prompt tokens: 10000 x 0.10 + 90000 x 0.01 + 1000 x 0.50.
        assert_eq!(
            estimate("claude-haiku-5-5", 10_000, 1000, 90_000, 0, None),
            Some(2400)
        );
        // One token more: 10001 x 0.50 + 90000 x 0.05 + 1000 x 2.50 = 12000.5.
        assert_eq!(
            estimate("claude-haiku-5-5", 10_001, 1000, 90_000, 0, None),
            Some(12_000)
        );
        // GPT-6.2 Sol, 272,000 in: 2000 x 2 + 260000 x 0.10 + 10000 x 2.50 + 100 x 10.
        assert_eq!(
            estimate("gpt-6.2-sol", 2000, 100, 260_000, 10_000, None),
            Some(56_000)
        );
        // One token more: 2001 x 4 + 260000 x 0.20 + 10000 x 5 + 100 x 15.
        assert_eq!(
            estimate("gpt-6.2-sol", 2001, 100, 260_000, 10_000, None),
            Some(111_504)
        );
    }

    #[test]
    fn a_dated_name_uses_its_base_and_an_unknown_one_gets_no_guess() {
        assert_eq!(
            estimate("claude-sonnet-4-5-20250929", 1000, 0, 0, 0, None),
            Some(3000)
        );
        for model in [
            "",
            "gpt-4",
            "claude-opus-5-7",
            "claude-sonnet-4-5-2025",
            "20250929",
        ] {
            assert_eq!(estimate(model, 10, 10, 0, 0, None), None, "{model}");
        }
    }

    #[test]
    fn cache_write_of_unknown_duration_yields_none() {
        assert_eq!(estimate("claude-sonnet-4-5", 0, 0, 0, 100, None), None);
        assert_eq!(estimate("gpt-5-codex", 0, 0, 0, 100, None), None);
    }

    #[test]
    fn a_reply_of_several_requests_gets_no_guess_above_the_long_prompt_limit() {
        let cost = |input: u64, whole: bool| {
            let mut row = json!({"model": "gpt-6.3-astra", "input": input, "output": 0});
            if whole {
                row["wholeReply"] = json!(true);
            }
            annotate(&mut row);
            row["estimatedCostMicros"].clone()
        };
        assert_eq!(cost(100_000, true), json!(800_000));
        assert_eq!(cost(300_000, true), Value::Null);
        assert_eq!(cost(300_000, false), json!(4_800_000));
    }

    #[test]
    fn annotate_adds_fields_and_keeps_unknowns_null() {
        let row = |model: &str, cost: Value| {
            let mut row = json!({
                "model": model, "input": 1_000_000, "output": 0, "cacheRead": 0,
                "cacheWrite": 1_000_000, "cacheWrite1h": 1_000_000, "costMicros": cost,
            });
            annotate(&mut row);
            (
                row["estimatedCostMicros"].clone(),
                row["rateVersion"].clone(),
            )
        };
        assert_eq!(
            row("claude-sonnet-4-5", Value::Null),
            (json!(9_000_000), json!(RATE_VERSION))
        );
        assert_eq!(row("mystery", Value::Null), (Value::Null, Value::Null));
        assert_eq!(
            row("claude-sonnet-4-5", json!(5)),
            (Value::Null, Value::Null)
        );
    }
}
