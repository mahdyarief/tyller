use super::*;
use tyller_cli::serve::{ServeBind, ServeOptions};

pub(super) enum StartError {
    NoAddress,
    NoDns,
    Permanent(String),
}

impl From<String> for StartError {
    fn from(error: String) -> Self {
        Self::Permanent(error)
    }
}

impl StartError {
    pub(super) fn message(self) -> String {
        match self {
            Self::NoAddress => {
                "No Tailscale address on this machine (100.64.0.0/10). Is Tailscale running?".into()
            }
            Self::NoDns => "Tailscale did not report a DNS name for this machine.".into(),
            Self::Permanent(error) => error,
        }
    }
}

#[derive(Default)]
pub(super) struct Startup {
    owner_intervened: watch::Sender<bool>,
    operation: tokio::sync::Mutex<()>,
}

impl Startup {
    pub(super) async fn override_launch(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.owner_intervened.send_replace(true);
        self.operation.lock().await
    }

    async fn launch<F, T>(&self, mut start: impl FnMut() -> F)
    where
        F: std::future::Future<Output = Result<T, StartError>>,
    {
        let mut cancelled = self.owner_intervened.subscribe();
        let mut delay = Duration::from_secs(1);
        loop {
            // Serialize the entire attempt with owner commands, never the backoff.
            let result = {
                let _guard = self.operation.lock().await;
                if *cancelled.borrow() {
                    return;
                }
                start().await
            };
            match result {
                Ok(_) => return,
                Err(StartError::Permanent(error)) => {
                    log::warn!("remote serve: {error}");
                    return;
                }
                Err(error) if delay == Duration::from_secs(1) => {
                    log::warn!("remote serve: {} Retrying.", error.message());
                }
                Err(_) => {}
            }
            tokio::select! {
                _ = cancelled.changed() => return,
                _ = tokio::time::sleep(delay) => {}
            }
            delay = (delay * 2).min(Duration::from_secs(15));
        }
    }
}

pub fn serve_at_launch(app: &tauri::AppHandle, options: ServeOptions) {
    let app = app.clone();
    let bind = match options.bind {
        ServeBind::Loopback => RemoteBind::Loopback,
        ServeBind::Tailscale => RemoteBind::Tailscale,
    };
    tauri::async_runtime::spawn(async move {
        let state = app.state::<WebRemoteState>();
        state
            .startup
            .launch(|| {
                start_listener(
                    &app,
                    &state,
                    bind,
                    options.port,
                    false,
                    options.https,
                    options.public_host.clone(),
                )
            })
            .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::future::ready;
    use tokio::time::Instant;

    #[tokio::test(start_paused = true)]
    async fn plain_http_starts_as_soon_as_the_address_appears() {
        let mut attempts = 0;
        Startup::default()
            .launch(|| {
                attempts += 1;
                ready(if attempts < 3 {
                    Err(StartError::NoAddress)
                } else {
                    Ok(())
                })
            })
            .await;
        assert_eq!(attempts, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_address_and_then_dns_with_capped_backoff() {
        let startup = Startup::default();
        let now = Instant::now();
        let mut attempts = Vec::new();
        startup
            .launch(|| {
                attempts.push(now.elapsed().as_secs());
                ready(match attempts.len() {
                    1..=3 => Err(StartError::NoAddress),
                    4..=7 => Err(StartError::NoDns),
                    _ => Ok(()),
                })
            })
            .await;
        assert_eq!(attempts, [0, 1, 3, 7, 15, 30, 45, 60]);
    }

    #[tokio::test(start_paused = true)]
    async fn stop_interrupts_wait_immediately() {
        let startup = Startup::default();
        let now = Instant::now();
        let attempts = Cell::new(0);
        tokio::join!(
            biased;
            startup.launch(|| {
                attempts.set(attempts.get() + 1);
                ready(Err::<(), _>(StartError::NoAddress))
            }),
            async { drop(startup.override_launch().await) }
        );
        assert_eq!(attempts.get(), 1);
        assert_eq!(now.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn permanent_bind_failure_ends_retries() {
        let mut attempts = 0;
        Startup::default()
            .launch(|| {
                attempts += 1;
                assert!(attempts <= 2);
                ready(Err::<(), _>(if attempts == 1 {
                    StartError::NoDns
                } else {
                    "address already in use".to_string().into()
                }))
            })
            .await;
        assert_eq!(attempts, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn owner_start_prevents_a_second_server_even_before_launch_is_polled() {
        let startup = Startup::default();
        let mut starts = 0;
        {
            let _guard = startup.override_launch().await;
            starts += 1;
        }
        startup
            .launch(|| {
                starts += 1;
                ready(Ok(()))
            })
            .await;
        assert_eq!(starts, 1);
    }
}
