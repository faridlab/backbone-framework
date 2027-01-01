//! Sending a mail leaves nothing of its people or its content in the log, at any level.

#[allow(dead_code)] // each test file uses its own part of the fake server
mod support;

use backbone_email::{EmailService, SmtpEmailService};
use base64::Engine as _;
use std::io::Write;
use std::sync::{Arc, Mutex};
use support::{config, message, start, Server};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("capture").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn no_address_name_subject_content_or_password_is_logged() {
    let captured = Captured::default();
    let writer = captured.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let accepting = SmtpEmailService::new(config(start(Server::Accepts), 5)).expect("service");
    accepting.send(message()).await.expect("the mail is taken");
    let refusing = Server::RefusesRecipient("550 5.1.1 <siti.rahma@reader.test> unknown");
    let refusing = SmtpEmailService::new(config(start(refusing), 5)).expect("service");
    refusing.send(message()).await.expect_err("refused");

    let log = String::from_utf8(captured.0.lock().expect("capture").clone()).expect("utf-8");
    assert!(
        log.contains("SMTP"),
        "the capture works and sends are still logged: {log}"
    );
    let sign_in = base64::engine::general_purpose::STANDARD
        .encode("\0mailbox-owner@sender.test\0a-mail-password");
    for private in [
        "siti.rahma",
        "Siti Rahma",
        "shop@sender.test",
        "Toko Melati",
        "Your code is ready",
        "482913",
        "mailbox-owner",
        "a-mail-password",
        sign_in.as_str(),
    ] {
        assert!(!log.contains(private), "the log holds {private:?}:\n{log}");
    }
}
