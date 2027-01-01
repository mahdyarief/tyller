//! How many levels of workers may stand below the Coordinator's own ones.

use super::Team;
use crate::modules::agent_tasks::MAX_ACTIVE_WORKERS_PER_SPACE;
use serde::{Deserialize, Deserializer};

/// Every worker above a part stays open while it waits, so a deeper chain than
/// the worker limit cannot exist.
pub const MAX: u32 = MAX_ACTIVE_WORKERS_PER_SPACE as u32 - 1;
const DEFAULT: u32 = 3;

impl Team {
    /// 0 means that only the Coordinator starts workers.
    pub fn sub_levels(&self) -> u32 {
        self.sub_worker_levels.unwrap_or(DEFAULT).min(MAX)
    }
}

/// An unknown stored value means the default instead of refusing the whole file.
pub(super) fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let levels = value.as_u64().and_then(|n| u32::try_from(n).ok());
    Ok(levels.filter(|n| *n <= MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_or_missing_value_is_the_default_and_the_rest_stays_readable() {
        let read = |extra: &str| -> Team {
            let team = serde_json::to_string(&Team::default()).unwrap();
            let team = team.strip_suffix('}').unwrap();
            serde_json::from_str(&format!("{team}{extra}}}")).unwrap()
        };
        for (extra, levels) in [
            ("", DEFAULT),
            (",\"subWorkerLevels\":0", 0),
            (",\"subWorkerLevels\":2", 2),
            (",\"subWorkerLevels\":99", DEFAULT),
            (",\"subWorkerLevels\":-1", DEFAULT),
            (",\"subWorkerLevels\":\"all\"", DEFAULT),
            (",\"subWorkerLevels\":null", DEFAULT),
        ] {
            assert_eq!(read(extra).sub_levels(), levels, "{extra}");
        }
    }
}
