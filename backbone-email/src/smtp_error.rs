//! Why an SMTP server did not take a mail, in fields a program can decide on.

use crate::EmailError;
use lettre::transport::smtp::Error as TransportError;
use std::fmt;

/// How far a send came before it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SmtpFailure {
    /// The mail cannot be sent as it is written; nothing was handed to the server.
    Unsendable,
    /// No connection to the server stood; nothing was handed to it.
    NotConnected,
    /// The server answered with a refusal: see [`SmtpSendError::code`].
    Refused,
    /// The connection broke or a time limit ran out. The server may still have taken the mail, so
    /// sending it again can deliver it twice.
    OutcomeUnknown,
}

/// A failed [`SmtpEmailService::send_detailed`](crate::SmtpEmailService::send_detailed).
///
/// A server's answer often repeats the recipient's address. `Display` and `Debug` therefore leave
/// its words out and are safe to log; [`Self::email_error`] has them.
#[non_exhaustive]
pub struct SmtpSendError {
    /// How far the send came.
    pub failure: SmtpFailure,
    /// The server's reply code, such as `550`; none when it did not refuse.
    pub code: Option<u16>,
    /// The enhanced status code of that reply (RFC 3463), such as `5.1.1`; none when the server
    /// gave none.
    pub enhanced_code: Option<String>,
    error: EmailError,
}

impl SmtpSendError {
    /// The same failure as [`EmailService::send`](crate::EmailService::send) returns it, with the
    /// server's own words.
    pub fn email_error(&self) -> &EmailError {
        &self.error
    }

    pub(crate) fn unsendable(error: EmailError) -> Self {
        Self::without_reply(SmtpFailure::Unsendable, error)
    }

    pub(crate) fn without_reply(failure: SmtpFailure, error: EmailError) -> Self {
        Self {
            failure,
            code: None,
            enhanced_code: None,
            error,
        }
    }

    pub(crate) fn from_transport(error: &TransportError) -> Self {
        let text = error.to_string();
        let code = error.status().map(u16::from);
        let failure = if code.is_some() {
            SmtpFailure::Refused
        } else if error.is_client() {
            SmtpFailure::Unsendable
        } else if error.is_tls() || text.starts_with("Connection error") {
            // lettre has no question for this kind; its text is the only sign of it.
            SmtpFailure::NotConnected
        } else {
            SmtpFailure::OutcomeUnknown
        };
        let enhanced_code = code
            .and_then(|_| std::error::Error::source(error))
            .and_then(|reply| enhanced_code(&reply.to_string()));
        Self {
            failure,
            code,
            enhanced_code,
            error: EmailError::SmtpSend(text),
        }
    }
}

impl fmt::Display for SmtpSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.failure {
            SmtpFailure::Unsendable => "the mail cannot be sent as it is written",
            SmtpFailure::NotConnected => "no connection to the SMTP server",
            SmtpFailure::Refused => "the SMTP server refused the mail",
            SmtpFailure::OutcomeUnknown => "the SMTP server did not confirm the mail",
        })?;
        if let Some(code) = self.code {
            write!(f, " ({code}")?;
            if let Some(enhanced) = &self.enhanced_code {
                write!(f, " {enhanced}")?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl fmt::Debug for SmtpSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpSendError")
            .field("failure", &self.failure)
            .field("code", &self.code)
            .field("enhanced_code", &self.enhanced_code)
            .finish_non_exhaustive()
    }
}

impl std::error::Error for SmtpSendError {}

impl From<SmtpSendError> for EmailError {
    fn from(error: SmtpSendError) -> Self {
        error.error
    }
}

/// The mail library's text without what the server said: `permanent error (550)` of
/// `permanent error (550): 5.1.1 <someone@example.com> unknown`, and `response error` of an answer
/// that is no SMTP, which the library repeats too. Any other text stays whole.
pub(crate) fn without_server_words(text: &str) -> &str {
    const ABOUT_AN_ANSWER: [&str; 3] = ["permanent error (", "transient error (", "response error"];
    match text.split_once(':') {
        Some((kind, _)) if ABOUT_AN_ANSWER.iter().any(|start| kind.starts_with(start)) => kind,
        _ => text,
    }
}

/// The enhanced status code a reply starts with: `class.subject.detail`, class 2, 4 or 5.
fn enhanced_code(reply: &str) -> Option<String> {
    let word = reply.split_whitespace().next()?;
    let parts: Vec<&str> = word.split('.').collect();
    let number = |part: &&str| {
        (1..=3).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    let is_code =
        parts.len() == 3 && matches!(parts[0], "2" | "4" | "5") && parts.iter().all(number);
    is_code.then(|| word.to_string())
}

#[cfg(test)]
#[path = "smtp_error_tests.rs"]
mod tests;
