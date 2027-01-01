//! SMTP email provider implementation

use crate::smtp_error::{SmtpFailure, SmtpSendError};
use crate::smtp_tracking::{SmtpEmailTracking, SmtpTrackingLog, TRACKED_MAILS};
use crate::{
    EmailDeliveryReport, EmailError, EmailMessage, EmailProviderConfig, EmailResult, EmailService,
    EmailServiceStats, EmailStatus,
};
use async_trait::async_trait;
use lettre::{
    message::{header::ContentType, MultiPart, SinglePart},
    transport::smtp::authentication::Credentials,
    transport::smtp::client::{Tls, TlsParameters},
    transport::smtp::extension::ClientId,
    transport::smtp::Error as TransportError,
    Message, SmtpTransport, Transport,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// The shortest default limit of a whole send; see [`SmtpEmailService::with_send_limit`].
const DEFAULT_SEND_LIMIT: Duration = Duration::from_secs(60);

/// What one network step may take when the configuration gives no timeout (`0`).
const DEFAULT_STEP_TIMEOUT: Duration = Duration::from_secs(60);

/// How many sends of one service may hold a thread at once. A send past its limit keeps its thread
/// until the server lets go, so a server that never does can hold this many and no more.
const MAX_THREADS: usize = 32;

/// Headers the message builder writes itself; a custom header of the same name would be a
/// duplicate, so it is not added.
const BUILDER_HEADERS: &[&str] = &[
    "from",
    "to",
    "cc",
    "bcc",
    "reply-to",
    "subject",
    "date",
    "mime-version",
    "content-type",
    "content-transfer-encoding",
    "sender",
];

/// Add a message's custom headers to the builder. A header the builder already writes is left to
/// the builder; `Message-ID` goes through its own setter; a value carrying CR or LF (an attempt to
/// inject headers) and a name that is not a valid header name are dropped with a warning.
fn apply_custom_headers(
    mut message: lettre::message::MessageBuilder,
    headers: &HashMap<String, String>,
) -> lettre::message::MessageBuilder {
    use lettre::message::header::{HeaderName, HeaderValue};
    let mut names: Vec<&String> = headers.keys().collect();
    names.sort();
    for name in names {
        let value = &headers[name];
        let lower = name.to_ascii_lowercase();
        if BUILDER_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if value.contains('\r') || value.contains('\n') {
            tracing::warn!(header = %name, "dropping a custom header whose value carries a line break");
            continue;
        }
        if lower == "message-id" {
            message = message.message_id(Some(value.clone()));
            continue;
        }
        match HeaderName::new_from_ascii(name.clone()) {
            Ok(header_name) => {
                message = message.raw_header(HeaderValue::new(header_name, value.clone()))
            }
            Err(_) => {
                tracing::warn!(header = %name, "dropping a custom header whose name is not a valid header name")
            }
        }
    }
    message
}
use chrono::Utc;

/// SMTP configuration. The password is in no `Debug` text and is never serialized; a host that must
/// store it takes it from [`Self::password`] itself.
#[derive(Clone, serde::Serialize)]
pub struct SmtpConfig {
    /// SMTP server hostname
    pub host: String,

    /// SMTP server port
    pub port: u16,

    /// Username for authentication
    pub username: Option<String>,

    /// Password for authentication
    #[serde(skip_serializing)]
    pub password: Option<String>,

    /// Use TLS/SSL
    pub use_tls: bool,

    /// Use SSL (implicit TLS)
    pub use_ssl: bool,

    /// How long one network step may take, in seconds: connecting, and each command with its
    /// answer. `0` means 60. A whole send has its own limit, see
    /// [`SmtpEmailService::with_send_limit`].
    pub timeout: u64,

    /// The name this client greets the server with (`EHLO`), such as `mail.example.com`. Without
    /// one, or with an empty one, the mail library uses this machine's host name.
    pub hello_name: Option<String>,
}

impl std::fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("has_username", &self.username.is_some())
            .field("has_password", &self.password.is_some())
            .field("use_tls", &self.use_tls)
            .field("use_ssl", &self.use_ssl)
            .field("timeout", &self.timeout)
            .field("hello_name", &self.hello_name)
            .finish()
    }
}

impl Default for SmtpConfig {
    fn default() -> Self {
        Self {
            host: "localhost".to_string(),
            port: 587,
            username: None,
            password: None,
            use_tls: true,
            use_ssl: false,
            timeout: 30,
            hello_name: None,
        }
    }
}

impl EmailProviderConfig for SmtpConfig {
    fn provider_name(&self) -> &'static str {
        "smtp"
    }

    fn validate(&self) -> Result<(), String> {
        if self.host.is_empty() {
            return Err("SMTP host cannot be empty".to_string());
        }

        if self.port == 0 {
            return Err("SMTP port must be greater than 0".to_string());
        }

        if self.use_tls && self.use_ssl {
            return Err("Cannot use both TLS and SSL".to_string());
        }

        // The name goes into a command line as it is, so a line break would start another command.
        if let Some(name) = &self.hello_name {
            if !name.bytes().all(|byte| byte.is_ascii_graphic()) {
                return Err("SMTP hello name must be a host name".to_string());
            }
        }

        Ok(())
    }

    fn to_json(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(self)
    }
}

/// SMTP email service
pub struct SmtpEmailService {
    config: SmtpConfig,
    transport: SmtpTransport,
    send_limit: Duration,
    threads: Arc<Semaphore>,
    // The last mails only, and only in this process (in production, use a database)
    tracking: Arc<Mutex<SmtpTrackingLog>>,
    // Simple statistics tracking
    stats: Arc<Mutex<EmailServiceStats>>,
}

impl SmtpEmailService {
    /// Create new SMTP email service
    pub fn new(config: SmtpConfig) -> EmailResult<Self> {
        config.validate().map_err(EmailError::ConfigError)?;

        // Create TLS parameters with proper certificate chain
        let tls_params = TlsParameters::builder(config.host.clone())
            .build()
            .map_err(|e| {
                EmailError::SmtpConnection(format!("TLS parameters build failed: {}", e))
            })?;

        // Create transport - handle SSL (port 465) vs STARTTLS (port 587)
        let mut builder = if config.use_ssl || config.port == 465 {
            // For SSL (port 465), use implicit TLS with builder_dangerous
            tracing::debug!(
                "Building SMTP transport with SSL/TLS wrapper for {}:{}",
                config.host,
                config.port
            );

            SmtpTransport::builder_dangerous(&config.host)
                .port(config.port)
                .tls(Tls::Wrapper(tls_params))
        } else if config.use_tls {
            // For STARTTLS (port 587)
            tracing::debug!(
                "Building SMTP transport with opportunistic TLS for {}:{}",
                config.host,
                config.port
            );

            SmtpTransport::relay(&config.host)
                .map_err(|e| EmailError::SmtpConnection(format!("Relay build failed: {}", e)))?
                .port(config.port)
                .tls(Tls::Opportunistic(tls_params))
        } else {
            // Plain connection (no TLS). relay() would REQUIRE STARTTLS
            // (lettre's relay builder enforces TLS), so a "none" server row
            // still handshook and died on self-signed dev certificates;
            // builder_dangerous + no tls() is the actual plaintext path.
            tracing::debug!(
                "Building plain SMTP transport for {}:{}",
                config.host,
                config.port
            );

            SmtpTransport::builder_dangerous(&config.host).port(config.port)
        };

        let step_timeout = match config.timeout {
            0 => DEFAULT_STEP_TIMEOUT,
            seconds => Duration::from_secs(seconds),
        };
        builder = builder.timeout(Some(step_timeout));
        if let (Some(username), Some(password)) = (&config.username, &config.password) {
            builder = builder.credentials(Credentials::new(username.clone(), password.clone()));
        }
        if let Some(name) = config.hello_name.as_ref().filter(|name| !name.is_empty()) {
            builder = builder.hello_name(ClientId::Domain(name.clone()));
        }
        let transport = builder.build();

        tracing::info!(
            host = %config.host,
            port = config.port,
            use_ssl = config.use_ssl,
            use_tls = config.use_tls,
            has_credentials = config.username.is_some(),
            "SMTP transport configured successfully"
        );

        Ok(Self {
            config,
            transport,
            send_limit: DEFAULT_SEND_LIMIT.max(step_timeout.saturating_mul(2)),
            threads: Arc::new(Semaphore::new(MAX_THREADS)),
            tracking: Arc::new(Mutex::new(SmtpTrackingLog::new(TRACKED_MAILS))),
            stats: Arc::new(Mutex::new(EmailServiceStats::default())),
        })
    }

    /// Limit a whole send, from the call to the server's last answer, connecting included. The
    /// default is 60 seconds, or twice [`SmtpConfig::timeout`] when that is longer.
    ///
    /// A send that reaches the limit fails with [`SmtpFailure::OutcomeUnknown`]: the server may
    /// still take the mail afterwards.
    #[must_use]
    pub fn with_send_limit(mut self, limit: Duration) -> Self {
        self.send_limit = limit;
        self
    }

    /// Builder for SMTP email service
    pub fn builder() -> SmtpServiceBuilder {
        SmtpServiceBuilder::new()
    }

    /// Convert EmailMessage to lettre Message
    fn convert_message(&self, email_message: &EmailMessage) -> EmailResult<Message> {
        let mut message = Message::builder();

        // Set sender - use proper format
        let from_addr = if let Some(name) = &email_message.from.name {
            if !name.is_empty() {
                format!("{} <{}>", name, email_message.from.email)
                    .parse()
                    .map_err(|e| EmailError::InvalidEmail(format!("Invalid from address: {}", e)))?
            } else {
                email_message
                    .from
                    .email
                    .clone()
                    .parse()
                    .map_err(|e| EmailError::InvalidEmail(format!("Invalid from address: {}", e)))?
            }
        } else {
            email_message
                .from
                .email
                .clone()
                .parse()
                .map_err(|e| EmailError::InvalidEmail(format!("Invalid from address: {}", e)))?
        };
        message = message.from(from_addr);

        // Set reply-to if specified
        if let Some(reply_to) = &email_message.reply_to {
            let reply_addr = if let Some(name) = &reply_to.name {
                if !name.is_empty() {
                    format!("{} <{}>", name, reply_to.email)
                        .parse()
                        .map_err(|e| {
                            EmailError::InvalidEmail(format!("Invalid reply-to address: {}", e))
                        })?
                } else {
                    reply_to.email.clone().parse().map_err(|e| {
                        EmailError::InvalidEmail(format!("Invalid reply-to address: {}", e))
                    })?
                }
            } else {
                reply_to.email.clone().parse().map_err(|e| {
                    EmailError::InvalidEmail(format!("Invalid reply-to address: {}", e))
                })?
            };
            message = message.reply_to(reply_addr);
        }

        // Add recipients
        for recipient in &email_message.recipients.to {
            let to_addr =
                if let Some(name) = &recipient.name {
                    if !name.is_empty() {
                        format!("{} <{}>", name, recipient.email)
                            .parse()
                            .map_err(|e| {
                                EmailError::InvalidEmail(format!("Invalid to address: {}", e))
                            })?
                    } else {
                        recipient.email.clone().parse().map_err(|e| {
                            EmailError::InvalidEmail(format!("Invalid to address: {}", e))
                        })?
                    }
                } else {
                    recipient.email.clone().parse().map_err(|e| {
                        EmailError::InvalidEmail(format!("Invalid to address: {}", e))
                    })?
                };
            message = message.to(to_addr);
        }

        for recipient in &email_message.recipients.cc {
            let cc_addr =
                if let Some(name) = &recipient.name {
                    if !name.is_empty() {
                        format!("{} <{}>", name, recipient.email)
                            .parse()
                            .map_err(|e| {
                                EmailError::InvalidEmail(format!("Invalid cc address: {}", e))
                            })?
                    } else {
                        recipient.email.clone().parse().map_err(|e| {
                            EmailError::InvalidEmail(format!("Invalid cc address: {}", e))
                        })?
                    }
                } else {
                    recipient.email.clone().parse().map_err(|e| {
                        EmailError::InvalidEmail(format!("Invalid cc address: {}", e))
                    })?
                };
            message = message.cc(cc_addr);
        }

        // BCC recipients are added during sending

        // Set subject
        message = message.subject(&email_message.subject);

        // Custom headers ride on the message: unsubscribe pairs, threading headers and the like.
        message = apply_custom_headers(message, &email_message.headers);

        // Build message content
        // lettre refuses to build a message that lacks a sender or a recipient.
        let built = |e: lettre::error::Error| {
            EmailError::InvalidEmail(format!("Could not build the message: {e}"))
        };
        let message = if let (Some(html_content), Some(text_content)) =
            (&email_message.html, &email_message.text)
        {
            // Multipart message with both HTML and text
            let text_part = SinglePart::builder()
                .header(ContentType::TEXT_PLAIN)
                .body(text_content.clone());

            let html_part = SinglePart::builder()
                .header(ContentType::TEXT_HTML)
                .body(html_content.clone());

            let multipart = MultiPart::alternative()
                .singlepart(text_part)
                .singlepart(html_part);

            message.multipart(multipart).map_err(built)?
        } else if let Some(html_content) = &email_message.html {
            // HTML only
            message
                .singlepart(
                    SinglePart::builder()
                        .header(ContentType::TEXT_HTML)
                        .body(html_content.clone()),
                )
                .map_err(built)?
        } else if let Some(text_content) = &email_message.text {
            // Text only
            message
                .singlepart(
                    SinglePart::builder()
                        .header(ContentType::TEXT_PLAIN)
                        .body(text_content.clone()),
                )
                .map_err(built)?
        } else {
            return Err(EmailError::ConfigError(
                "Email must have either text or HTML content".to_string(),
            ));
        };

        Ok(message)
    }

    /// Render template with provided data
    fn render_template(
        &self,
        template: &str,
        data: &HashMap<String, serde_json::Value>,
    ) -> EmailResult<String> {
        // Simple template rendering (in production, use a proper template engine like Handlebars or Tera)
        let mut rendered = template.to_string();

        for (key, value) in data {
            let placeholder = format!("{{{{{}}}}}", key);
            let replacement = match value {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            rendered = rendered.replace(&placeholder, &replacement);
        }

        // Also handle conditional blocks {{#if key}}...{{/if}}
        let mut result = rendered;
        for (key, value) in data {
            let if_pattern = format!("{{{{#if {}}}}}", key);
            let end_if_pattern = "{{/if}}";

            if let Some(start_idx) = result.find(&if_pattern) {
                if let Some(end_idx) = result.find(end_if_pattern) {
                    let content_between = &result[start_idx + if_pattern.len()..end_idx];
                    let should_include = match value {
                        serde_json::Value::Bool(true) => true,
                        serde_json::Value::String(s) if !s.is_empty() => true,
                        serde_json::Value::Number(n) if n.as_f64().unwrap_or(0.0) != 0.0 => true,
                        serde_json::Value::Array(a) if !a.is_empty() => true,
                        serde_json::Value::Object(o) if !o.is_empty() => true,
                        _ => false,
                    };

                    let replacement = if should_include { content_between } else { "" };
                    result = result.replace(
                        &result[start_idx..=end_idx + end_if_pattern.len() - 1],
                        replacement,
                    );
                }
            }
        }

        Ok(result)
    }

    /// Update statistics
    fn update_stats(&self, status: EmailStatus) {
        if let Ok(mut stats) = self.stats.lock() {
            match status {
                EmailStatus::Sent => {
                    stats.total_sent += 1;
                }
                EmailStatus::Failed => {
                    stats.total_failed += 1;
                }
                EmailStatus::Bounced => {
                    stats.total_bounced += 1;
                }
                EmailStatus::Opened => {
                    stats.total_opened += 1;
                }
                EmailStatus::Clicked => {
                    stats.total_clicked += 1;
                }
                _ => {}
            }
        }
    }
}

impl SmtpEmailService {
    /// Send one message, like [`EmailService::send`], and describe a failure in fields: the
    /// server's reply code, its enhanced status code, and whether the mail may still arrive.
    ///
    /// Needs a Tokio runtime with its timer on, as every send does.
    ///
    /// # Errors
    ///
    /// An [`SmtpSendError`] when the server did not confirm that it took the mail.
    pub async fn send_detailed(
        &self,
        message: EmailMessage,
    ) -> Result<EmailDeliveryReport, SmtpSendError> {
        let (report, failure) = self
            .deliver(message)
            .await
            .map_err(SmtpSendError::unsendable)?;
        failure.map_or(Ok(report), Err)
    }

    /// Run `work` on a thread of its own, for no longer than the send limit. lettre blocks its
    /// thread until the server answers, which would stop every other task of that thread.
    async fn within_limit<T: Send + 'static>(
        &self,
        work: impl FnOnce(&SmtpTransport) -> Result<T, TransportError> + Send + 'static,
    ) -> Result<T, SmtpSendError> {
        let began = Instant::now();
        let waiting = Arc::clone(&self.threads).acquire_owned();
        let Ok(Ok(thread)) = tokio::time::timeout(self.send_limit, waiting).await else {
            return Err(SmtpSendError::without_reply(
                SmtpFailure::NotConnected,
                EmailError::SmtpSend("too many sends are waiting for the SMTP server".to_string()),
            ));
        };
        let transport = self.transport.clone();
        let working = tokio::task::spawn_blocking(move || {
            let _held = thread;
            work(&transport)
        });
        let left = self.send_limit.saturating_sub(began.elapsed());
        let unknown = |why: String| {
            SmtpSendError::without_reply(SmtpFailure::OutcomeUnknown, EmailError::SmtpSend(why))
        };
        match tokio::time::timeout(left, working).await {
            Ok(Ok(result)) => result.map_err(|error| SmtpSendError::from_transport(&error)),
            Ok(Err(stopped)) => Err(unknown(format!("the send stopped: {stopped}"))),
            Err(_) => Err(unknown(format!(
                "the SMTP server did not finish within {:?}",
                self.send_limit
            ))),
        }
    }

    /// Hand one message to the SMTP server and describe what happened. A refused or unreachable
    /// server is not an `Err` here: it is a report with status `Failed` beside its cause, so a
    /// caller sending to many recipients keeps one report per recipient.
    async fn deliver(
        &self,
        message: EmailMessage,
    ) -> EmailResult<(EmailDeliveryReport, Option<SmtpSendError>)> {
        // Validate message
        message.validate().map_err(EmailError::Other)?;

        // Convert message
        let smtp_message = self.convert_message(&message)?;

        // Note: BCC recipients need to be handled differently in lettre
        // For simplicity, we'll skip BCC in this implementation

        let failure = self
            .within_limit(move |transport| transport.send(&smtp_message))
            .await
            .err();

        // Neither the message nor the server's words: both name people.
        match &failure {
            None => tracing::debug!("SMTP send accepted"),
            Some(failure) => tracing::debug!(%failure, "SMTP send failed"),
        }

        let (status, error) = match &failure {
            None => (EmailStatus::Sent, None),
            Some(failure) => (
                EmailStatus::Failed,
                Some(match failure.email_error() {
                    EmailError::SmtpSend(text) => text.clone(),
                    other => other.to_string(),
                }),
            ),
        };

        // Store tracking information
        let tracking_data = SmtpEmailTracking {
            status,
            delivered_at: if status == EmailStatus::Sent {
                Some(Utc::now())
            } else {
                None
            },
            error: error.clone(),
            opened_at: None,
            clicked_at: Vec::new(),
        };

        if let Ok(mut tracking) = self.tracking.lock() {
            tracking.insert(message.id.clone(), tracking_data);
        }

        // Update statistics
        self.update_stats(status);

        // Create delivery report
        let report = EmailDeliveryReport {
            message_id: message.id.clone(),
            status,
            provider_message_id: None, // SMTP doesn't always provide message IDs
            delivered_at: if status == EmailStatus::Sent {
                Some(Utc::now())
            } else {
                None
            },
            error,
            bounce_reason: None,
            opened_at: None,
            clicked_at: Vec::new(),
            metadata: {
                let mut meta = HashMap::new();
                meta.insert("provider".to_string(), "smtp".to_string());
                meta.insert("host".to_string(), self.config.host.clone());
                meta.insert("port".to_string(), self.config.port.to_string());
                meta
            },
        };

        Ok((report, failure))
    }
}

#[async_trait]
impl EmailService for SmtpEmailService {
    /// Send one message. Returns `Ok` only when the server accepted it; a server that is down,
    /// refuses the connection or rejects the message is an `Err`, never a report that reads as
    /// sent. A caller that ignores the report's status therefore cannot mistake a failure for
    /// success.
    async fn send(&self, message: EmailMessage) -> EmailResult<EmailDeliveryReport> {
        self.send_detailed(message).await.map_err(EmailError::from)
    }

    async fn send_template(
        &self,
        template_name: &str,
        recipients: Vec<String>,
        template_data: HashMap<String, serde_json::Value>,
    ) -> EmailResult<Vec<EmailDeliveryReport>> {
        // For SMTP, we need to implement template rendering ourselves
        // This is a simplified implementation - in production, use a proper template engine

        // Get template content (in a real implementation, this would come from a template store)
        // Double braces are intentional for Handlebars/Mustache templating syntax
        #[allow(clippy::useless_format)]
        let html_template = format!(
            "<html><body><h1>Hello {{{{name}}}}!</h1><p>{{#if message}}<p>{{{{message}}}}</p>{{/if}}</p><p>Best regards,<br>{{{{company}}}}</p></body></html>"
        );

        #[allow(clippy::useless_format)]
        let text_template = format!(
            "Hello {{{{name}}}}!\n\n{{#if message}}<p>{{{{message}}}}</p>{{/if}}\n\nBest regards,\n{{{{company}}}}"
        );

        let mut reports = Vec::new();

        for recipient_email in recipients {
            // Render HTML template
            let rendered_html = self
                .render_template(&html_template, &template_data.clone())
                .unwrap_or_else(|_| "Template rendering failed".to_string());

            // Render text template
            let rendered_text = self
                .render_template(&text_template, &template_data.clone())
                .unwrap_or_else(|_| "Template rendering failed".to_string());

            // Create email message
            let email_message = EmailMessage::builder()
                .from("noreply@example.com")
                .to(recipient_email.as_str())
                .subject(format!("Template: {}", template_name))
                .html(rendered_html)
                .text(rendered_text)
                .build();

            // Send the rendered email
            let (report, _) = self.deliver(email_message).await?;
            reports.push(report);
        }

        Ok(reports)
    }

    async fn get_delivery_status(
        &self,
        message_id: &str,
    ) -> EmailResult<Option<EmailDeliveryReport>> {
        // Use our internal tracking system
        if let Ok(tracking) = self.tracking.lock() {
            if let Some(tracking_data) = tracking.get(message_id) {
                let report = EmailDeliveryReport {
                    message_id: message_id.to_string(),
                    status: tracking_data.status,
                    provider_message_id: None,
                    delivered_at: tracking_data.delivered_at,
                    error: tracking_data.error.clone(),
                    bounce_reason: None,
                    opened_at: tracking_data.opened_at,
                    clicked_at: tracking_data.clicked_at.clone(),
                    metadata: {
                        let mut meta = HashMap::new();
                        meta.insert("provider".to_string(), "smtp".to_string());
                        meta.insert("tracking_source".to_string(), "internal".to_string());
                        meta
                    },
                };
                return Ok(Some(report));
            }
        }
        Ok(None)
    }

    async fn cancel_scheduled(&self, message_id: &str) -> EmailResult<bool> {
        // For SMTP, scheduled emails are typically handled at the application level
        // Check if the message exists and update its status
        if let Ok(mut tracking) = self.tracking.lock() {
            if let Some(tracking_data) = tracking.get_mut(message_id) {
                // If the message is still pending, we can "cancel" it by marking as failed
                match tracking_data.status {
                    EmailStatus::Pending => {
                        tracking_data.status = EmailStatus::Failed;
                        tracking_data.error = Some("Email cancelled by user".to_string());
                        self.update_stats(EmailStatus::Failed);
                        return Ok(true);
                    }
                    _ => return Ok(false), // Cannot cancel already sent emails
                }
            }
        }
        Ok(false)
    }

    async fn get_stats(&self) -> EmailResult<EmailServiceStats> {
        // Return our internal statistics
        if let Ok(stats) = self.stats.lock() {
            Ok(stats.clone())
        } else {
            Ok(EmailServiceStats::default())
        }
    }

    async fn validate_config(&self) -> EmailResult<bool> {
        Ok(self.config.validate().is_ok())
    }

    async fn test_connection(&self) -> EmailResult<bool> {
        // Test connection by sending a test message (without actually sending)
        match self.within_limit(SmtpTransport::test_connection).await {
            Ok(_) => Ok(true),
            Err(failure) => Err(match EmailError::from(failure) {
                EmailError::SmtpSend(text) => EmailError::SmtpConnection(text),
                other => other,
            }),
        }
    }
}

/// SMTP service builder
pub struct SmtpServiceBuilder {
    config: SmtpConfig,
}

impl SmtpServiceBuilder {
    /// Create new builder
    pub fn new() -> Self {
        Self {
            config: SmtpConfig::default(),
        }
    }

    /// Set SMTP host
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.config.host = host.into();
        self
    }

    /// Set SMTP port
    pub fn port(mut self, port: u16) -> Self {
        self.config.port = port;
        self
    }

    /// Set credentials
    pub fn credentials(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.config.username = Some(username.into());
        self.config.password = Some(password.into());
        self
    }

    /// Enable/disable TLS
    pub fn use_tls(mut self, enabled: bool) -> Self {
        self.config.use_tls = enabled;
        self
    }

    /// Enable/disable SSL
    pub fn use_ssl(mut self, enabled: bool) -> Self {
        self.config.use_ssl = enabled;
        self
    }

    /// Set how many seconds one network step may take
    pub fn timeout(mut self, seconds: u64) -> Self {
        self.config.timeout = seconds;
        self
    }

    /// Set hello name
    pub fn hello_name(mut self, name: impl Into<String>) -> Self {
        self.config.hello_name = Some(name.into());
        self
    }

    /// Build SMTP service
    pub fn build(self) -> EmailResult<SmtpEmailService> {
        SmtpEmailService::new(self.config)
    }
}

impl Default for SmtpServiceBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;

    fn rendered(headers: &[(&str, &str)]) -> String {
        let map: HashMap<String, String> = headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let builder = Message::builder()
            .from("sender@example.test".parse().unwrap())
            .to("someone@example.test".parse().unwrap())
            .subject("hello");
        let message = apply_custom_headers(builder, &map)
            .body(String::from("body"))
            .unwrap();
        String::from_utf8(message.formatted()).unwrap()
    }

    #[test]
    fn custom_headers_reach_the_message() {
        let out = rendered(&[
            ("List-Unsubscribe", "<https://example.test/u/1>"),
            ("List-Unsubscribe-Post", "List-Unsubscribe=One-Click"),
            ("In-Reply-To", "<a@example.test>"),
        ]);
        assert!(
            out.contains("List-Unsubscribe: <https://example.test/u/1>"),
            "{out}"
        );
        assert!(
            out.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click"),
            "{out}"
        );
        assert!(out.contains("In-Reply-To: <a@example.test>"), "{out}");
    }

    #[test]
    fn builder_headers_and_injection_attempts_are_not_added() {
        let out = rendered(&[
            ("To", "evil@example.test"),
            ("X-Note", "a\r\nBcc: evil@example.test"),
        ]);
        assert!(!out.contains("evil@example.test"), "{out}");
        assert_eq!(out.matches("To: ").count(), 1, "{out}");
    }
}
