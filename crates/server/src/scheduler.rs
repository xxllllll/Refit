//! Background update-detection scheduler supporting validated Cron expressions
//! (5-field Unix cron as well as 6/7-field cron) and fixed-interval polling with
//! instant hot reload on settings changes.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use chrono::Local;
use cron::Schedule;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::crypto::MasterKey;
use crate::db::Database;
use crate::orchestrator::{Orchestrator, OrchestratorError};

const MIN_POLL_INTERVAL_SECS: u64 = 30;

/// Parse and strictly validate a Cron expression.
///
/// Accepts standard 5-field Unix cron (`min hour dom month dow`, automatically
/// prefixed with `0 ` seconds) as well as 6-field (`sec min hour dom month dow`)
/// and 7-field expressions accepted natively by the `cron` crate.
pub fn parse_cron_schedule(expr: &str) -> Result<Schedule, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err("Cron 表达式不能为空".to_string());
    }

    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    let normalized = match fields.len() {
        5 => format!("0 {}", fields.join(" ")),
        6 | 7 => fields.join(" "),
        n => {
            return Err(format!(
                "无效的 Cron 表达式（期望 5 段标准格式或 6/7 段含秒格式，实际为 {n} 段）"
            ));
        }
    };

    Schedule::from_str(&normalized).map_err(|e| format!("无效的 Cron 表达式：{e}"))
}

/// Handle allowing API handlers to immediately hot-reload the background scheduler.
#[derive(Clone)]
pub struct SchedulerHandle {
    reload_notify: Arc<Notify>,
}

impl SchedulerHandle {
    pub fn new() -> Self {
        Self {
            reload_notify: Arc::new(Notify::new()),
        }
    }

    /// Wake the scheduler loop so it immediately picks up updated settings.
    pub fn reload(&self) {
        self.reload_notify.notify_one();
    }

    /// Start the background scheduler loop until `shutdown` is cancelled.
    pub fn spawn(
        &self,
        db: Database,
        crypto: MasterKey,
        orchestrator: Orchestrator,
        shutdown: CancellationToken,
    ) {
        let notify = Arc::clone(&self.reload_notify);
        tokio::spawn(async move {
            // Perform a quick local container sync right after boot so the UI
            // immediately has an accurate container inventory.
            orchestrator.initial_local_sync().await;

            loop {
                let settings = match db.load_settings(&crypto).await {
                    Ok(s) => s,
                    Err(err) => {
                        warn!(error = %err, "scheduler failed to load settings; using defaults");
                        Default::default()
                    }
                };

                let wait_duration = compute_next_wait(
                    settings.schedule_cron.as_deref(),
                    settings.poll_interval_secs,
                );
                debug!(
                    wait_secs = wait_duration.as_secs(),
                    cron = settings.schedule_cron.as_deref().unwrap_or("<interval>"),
                    "scheduler armed for next detection cycle"
                );

                tokio::select! {
                    _ = shutdown.cancelled() => {
                        info!("scheduler shutting down");
                        break;
                    }
                    _ = notify.notified() => {
                        info!("scheduler settings reloaded; recalculating next run");
                        continue;
                    }
                    _ = tokio::time::sleep(wait_duration) => {
                        match orchestrator.trigger_detect(None, true).await {
                            Ok(job_id) => {
                                info!(job_id = %job_id, "scheduled detection triggered");
                            }
                            Err(OrchestratorError::ServiceUnavailable(msg)) => {
                                debug!(reason = %msg, "scheduled detection skipped: no online hosts");
                            }
                            Err(err) => {
                                warn!(error = %err, "scheduled detection trigger failed");
                            }
                        }
                    }
                }
            }
        });
    }
}

impl Default for SchedulerHandle {
    fn default() -> Self {
        Self::new()
    }
}

fn compute_next_wait(schedule_cron: Option<&str>, poll_interval_secs: u64) -> Duration {
    if let Some(expr) = schedule_cron.map(str::trim).filter(|s| !s.is_empty()) {
        match parse_cron_schedule(expr) {
            Ok(schedule) => {
                let now = Local::now();
                if let Some(next) = schedule.after(&now).next() {
                    let delta = (next - now).to_std().unwrap_or(Duration::from_secs(1));
                    return delta.max(Duration::from_secs(1));
                }
            }
            Err(err) => {
                warn!(cron = expr, error = %err, "stored cron expression invalid; falling back to poll interval");
            }
        }
    }

    Duration::from_secs(poll_interval_secs.max(MIN_POLL_INTERVAL_SECS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_5_and_6_field_cron_and_rejects_invalid() {
        assert!(parse_cron_schedule("0 */6 * * *").is_ok());
        assert!(parse_cron_schedule("*/15 * * * *").is_ok());
        assert!(parse_cron_schedule("0 30 2 * * *").is_ok());

        assert!(parse_cron_schedule("").is_err());
        assert!(parse_cron_schedule("not a cron").is_err());
        assert!(parse_cron_schedule("99 * * * *").is_err());
        assert!(parse_cron_schedule("* * *").is_err());
    }

    #[test]
    fn next_wait_respects_minimum_poll_interval() {
        assert_eq!(compute_next_wait(None, 5), Duration::from_secs(30));
        assert_eq!(compute_next_wait(None, 300), Duration::from_secs(300));
        assert!(compute_next_wait(Some("*/5 * * * *"), 300) >= Duration::from_secs(1));
    }
}
