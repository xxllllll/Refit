//! Concise Chinese event notifications via Telegram Bot API, Bark, and
//! HMAC-SHA256 signed generic Webhooks.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use refit_protocol::{NotificationConfig, TestNotificationResponse};
use serde_json::json;
use tracing::warn;

use crate::crypto::hmac_sha256_hex;

/// Structured notification payload delivered to configured channels.
#[derive(Debug, Clone)]
pub struct NotifyEvent {
    pub event_type: String,
    pub title: String,
    pub body: String,
    pub host_name: Option<String>,
    pub container_name: Option<String>,
    pub status: Option<String>,
}

#[derive(Clone)]
pub struct Notifier {
    client: reqwest::Client,
}

impl Default for Notifier {
    fn default() -> Self {
        Self::new()
    }
}

impl Notifier {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("Refit/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("failed to build reqwest client for notifier");
        Self { client }
    }

    /// Deliver an operational event when notifications are enabled.
    /// Errors are logged and never panic the caller.
    pub async fn notify_event(&self, cfg: &NotificationConfig, event: &NotifyEvent) {
        if !cfg.enabled {
            return;
        }
        let outcomes = self.dispatch_channels(cfg, event, None).await;
        for (channel, res) in outcomes {
            if let Err(err) = res {
                warn!(channel = channel, error = %err, "notification delivery failed");
            }
        }
    }

    /// Send a test message to all configured channels (or a specific channel),
    /// returning detailed pass/fail status without swallowing errors.
    pub async fn send_test(
        &self,
        cfg: &NotificationConfig,
        channel: Option<&str>,
    ) -> TestNotificationResponse {
        let event = NotifyEvent {
            event_type: "test".to_string(),
            title: "Refit 测试通知".to_string(),
            body: format!(
                "这是一条来自 Refit 控制平面的测试推送（{}）。",
                Utc::now().format("%Y-%m-%d %H:%M:%S UTC")
            ),
            host_name: Some("local".to_string()),
            container_name: None,
            status: Some("ok".to_string()),
        };

        let outcomes = self.dispatch_channels(cfg, &event, channel).await;
        if outcomes.is_empty() {
            let msg = match channel {
                Some(ch) => format!("通知渠道「{ch}」尚未配置完整参数"),
                None => "尚未配置任何通知渠道（Telegram / Bark / Webhook）".to_string(),
            };
            return TestNotificationResponse {
                ok: false,
                message: msg,
            };
        }

        let mut succeeded = Vec::new();
        let mut failed = Vec::new();
        for (name, res) in outcomes {
            match res {
                Ok(()) => succeeded.push(name),
                Err(err) => failed.push(format!("{name}: {err}")),
            }
        }

        if failed.is_empty() {
            TestNotificationResponse {
                ok: true,
                message: format!("测试通知已发送至：{}", succeeded.join("、")),
            }
        } else if succeeded.is_empty() {
            TestNotificationResponse {
                ok: false,
                message: format!("测试通知发送失败：{}", failed.join("；")),
            }
        } else {
            TestNotificationResponse {
                ok: false,
                message: format!(
                    "部分渠道成功（{}），以下渠道失败：{}",
                    succeeded.join("、"),
                    failed.join("；")
                ),
            }
        }
    }

    async fn dispatch_channels(
        &self,
        cfg: &NotificationConfig,
        event: &NotifyEvent,
        filter_channel: Option<&str>,
    ) -> Vec<(&'static str, Result<()>)> {
        let filter = filter_channel
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let wants = |name: &str| filter.as_deref().is_none_or(|f| f == name);

        let mut results = Vec::new();

        if wants("telegram")
            && let (Some(token), Some(chat_id)) = (
                cfg.telegram_bot_token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                cfg.telegram_chat_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            )
        {
            results.push(("Telegram", self.send_telegram(token, chat_id, event).await));
        }

        if wants("bark")
            && let Some(bark_url) = cfg
                .bark_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            results.push(("Bark", self.send_bark(bark_url, event).await));
        }

        if wants("webhook")
            && let Some(webhook_url) = cfg
                .webhook_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            results.push((
                "Webhook",
                self.send_webhook(webhook_url, cfg.webhook_secret.as_deref(), event)
                    .await,
            ));
        }

        results
    }

    async fn send_telegram(
        &self,
        bot_token: &str,
        chat_id: &str,
        event: &NotifyEvent,
    ) -> Result<()> {
        let url = format!("https://api.telegram.org/bot{bot_token}/sendMessage");
        let text = format!("{}\n{}", event.title, event.body);
        let resp = self
            .client
            .post(&url)
            .json(&json!({
                "chat_id": chat_id,
                "text": text,
                "disable_web_page_preview": true,
            }))
            .send()
            .await
            .context("Telegram 请求失败")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            bail!("HTTP {status}: {}", truncate_detail(&detail));
        }
        Ok(())
    }

    async fn send_bark(&self, bark_url: &str, event: &NotifyEvent) -> Result<()> {
        let target = bark_url.trim_end_matches('/');
        let resp = self
            .client
            .post(target)
            .json(&json!({
                "title": event.title,
                "body": event.body,
                "group": "Refit",
            }))
            .send()
            .await
            .context("Bark 请求失败")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            bail!("HTTP {status}: {}", truncate_detail(&detail));
        }
        Ok(())
    }

    async fn send_webhook(
        &self,
        webhook_url: &str,
        secret: Option<&str>,
        event: &NotifyEvent,
    ) -> Result<()> {
        let body_value = json!({
            "event": event.event_type,
            "title": event.title,
            "body": event.body,
            "hostName": event.host_name,
            "containerName": event.container_name,
            "status": event.status,
            "timestamp": Utc::now().to_rfc3339(),
        });
        let body_bytes =
            serde_json::to_vec(&body_value).context("failed to encode webhook payload")?;

        let mut req = self
            .client
            .post(webhook_url)
            .header("Content-Type", "application/json")
            .header("X-Refit-Event", &event.event_type);

        if let Some(sec) = secret.map(str::trim).filter(|s| !s.is_empty()) {
            let sig = hmac_sha256_hex(sec, &body_bytes)?;
            req = req.header("X-Refit-Signature", format!("sha256={sig}"));
        }

        let resp = req.body(body_bytes).send().await.context("Webhook 请求失败")?;
        if !resp.status().is_success() {
            let status = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            bail!("HTTP {status}: {}", truncate_detail(&detail));
        }
        Ok(())
    }
}

fn truncate_detail(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= 160 {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(160).collect();
        out.push_str("...");
        out
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Bytes;
    use axum::http::HeaderMap;
    use axum::routing::post;
    use tokio::sync::oneshot;

    use super::*;

    #[tokio::test]
    async fn webhook_test_delivers_signed_json_and_handles_empty_config() {
        let notifier = Notifier::new();

        // Unconfigured channels must fail clearly rather than silently reporting ok.
        let empty_res = notifier
            .send_test(&NotificationConfig::default(), None)
            .await;
        assert!(!empty_res.ok);

        // Start a local HTTP server to capture webhook body and HMAC signature.
        let (tx, rx) = oneshot::channel::<(String, Vec<u8>)>();
        let tx_cell = std::sync::Arc::new(tokio::sync::Mutex::new(Some(tx)));

        let app = Router::new().route(
            "/hook",
            post({
                let tx_cell = tx_cell.clone();
                move |headers: HeaderMap, body: Bytes| {
                    let tx_cell = tx_cell.clone();
                    async move {
                        let sig = headers
                            .get("x-refit-signature")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        if let Some(sender) = tx_cell.lock().await.take() {
                            let _ = sender.send((sig, body.to_vec()));
                        }
                        "ok"
                    }
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cfg = NotificationConfig {
            webhook_url: Some(format!("http://{addr}/hook")),
            webhook_secret: Some("whsec_test_123".into()),
            webhook_secret_configured: true,
            enabled: true,
            ..Default::default()
        };

        let res = notifier.send_test(&cfg, Some("webhook")).await;
        assert!(res.ok, "expected ok, got: {}", res.message);

        let (sig, payload) = rx.await.unwrap();
        let expected_sig = format!("sha256={}", hmac_sha256_hex("whsec_test_123", &payload).unwrap());
        assert_eq!(sig, expected_sig);
    }
}
