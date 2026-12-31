//! A mail server that hangs must not hold a send for longer than the configuration says.

#[allow(dead_code)] // each test file uses its own part of the fake server
mod support;

use backbone_email::{EmailError, EmailService, SmtpEmailService, SmtpFailure};
use std::time::{Duration, Instant};
use support::{config, message, start, Server};

#[tokio::test]
async fn a_silent_server_is_given_up_after_the_configured_timeout() {
    let service = SmtpEmailService::new(config(start(Server::Silent), 1)).expect("service");

    let began = Instant::now();
    let outcome = service.send(message()).await;

    assert!(
        matches!(outcome, Err(EmailError::SmtpSend(_))),
        "{outcome:?}"
    );
    assert!(
        began.elapsed() < Duration::from_secs(10),
        "the one-second timeout was not used: the send took {:?}",
        began.elapsed()
    );
}

#[tokio::test]
async fn a_server_that_answers_drop_by_drop_is_given_up_after_the_send_limit() {
    let service = SmtpEmailService::new(config(start(Server::Drips), 5))
        .expect("service")
        .with_send_limit(Duration::from_secs(1));

    let began = Instant::now();
    // The test runs on one thread: this tick also proves that a send does not hold it.
    let (outcome, ()) = tokio::join!(
        service.send_detailed(message()),
        tokio::time::sleep(Duration::from_millis(50))
    );

    assert_eq!(
        outcome.map(drop).map_err(|e| (e.failure, e.code)),
        Err((SmtpFailure::OutcomeUnknown, None))
    );
    assert!(
        began.elapsed() < Duration::from_secs(4),
        "{:?}",
        began.elapsed()
    );
    assert!(service.test_connection().await.is_err());
}

#[tokio::test]
async fn a_refusal_names_the_servers_codes_and_keeps_its_words_out_of_the_error_text() {
    let refusing = Server::RefusesRecipient("550 5.1.1 <siti.rahma@reader.test> unknown");
    let service = SmtpEmailService::new(config(start(refusing), 5)).expect("service");

    let error = service.send_detailed(message()).await.expect_err("refused");
    assert_eq!(error.failure, SmtpFailure::Refused);
    assert_eq!(error.code, Some(550));
    assert_eq!(error.enhanced_code.as_deref(), Some("5.1.1"));
    assert_eq!(
        error.to_string(),
        "the SMTP server refused the mail (550 5.1.1)"
    );
    assert!(!format!("{error:?}").contains("siti"), "{error:?}");

    // The plain `send` answers what it always did, the server's words included.
    let plain = service.send(message()).await.expect_err("refused");
    let words = "SMTP send error: permanent error (550): 5.1.1 <siti.rahma@reader.test> unknown";
    assert_eq!(plain.to_string(), words);
    assert_eq!(error.email_error().to_string(), words);
}

#[tokio::test]
async fn a_server_that_is_not_there_was_handed_nothing() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let service = SmtpEmailService::new(config(port, 5)).expect("service");

    let error = service
        .send_detailed(message())
        .await
        .expect_err("no server");
    assert_eq!(
        (error.failure, error.code),
        (SmtpFailure::NotConnected, None)
    );
}
