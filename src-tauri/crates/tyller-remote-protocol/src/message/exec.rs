//! `ExecSpec` as it crosses the wire.

use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tyller_workspace_core::exec::capture::Limits;
use tyller_workspace_core::exec::ExecSpec;

/// `ExecSpec` as it crosses the wire. Arguments and the environment are
/// text: the remote side is Linux, where they arrive as UTF-8 from the app
/// anyway, and a name that is not valid Unicode is refused rather than
/// approximated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireExecSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    #[serde(with = "serde_bytes")]
    pub stdin: Option<Vec<u8>>,
    pub timeout_ms: u64,
    pub limits: Limits,
}

impl TryFrom<&ExecSpec> for WireExecSpec {
    type Error = io::Error;

    fn try_from(spec: &ExecSpec) -> io::Result<Self> {
        let text = |value: &std::ffi::OsStr| {
            value.to_str().map(str::to_owned).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a remote command's arguments and environment must be valid Unicode",
                )
            })
        };
        Ok(Self {
            program: spec.program.clone(),
            args: spec
                .args
                .iter()
                .map(|arg| text(arg))
                .collect::<io::Result<_>>()?,
            cwd: spec.cwd.clone(),
            env: spec
                .env
                .iter()
                .map(|(key, value)| Ok((text(key)?, text(value)?)))
                .collect::<io::Result<_>>()?,
            env_remove: spec
                .env_remove
                .iter()
                .map(|key| text(key))
                .collect::<io::Result<_>>()?,
            stdin: spec.stdin.clone(),
            timeout_ms: u64::try_from(spec.timeout.as_millis()).unwrap_or(u64::MAX),
            limits: spec.limits,
        })
    }
}

impl From<WireExecSpec> for ExecSpec {
    fn from(spec: WireExecSpec) -> Self {
        Self {
            program: spec.program,
            args: spec.args.into_iter().map(Into::into).collect(),
            cwd: spec.cwd,
            env: spec
                .env
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
            env_remove: spec.env_remove.into_iter().map(Into::into).collect(),
            stdin: spec.stdin,
            timeout: Duration::from_millis(spec.timeout_ms),
            limits: spec.limits,
        }
    }
}
