//! One mail through a local mail catcher such as Mailpit, when one is named:
//!
//! ```text
//! SMTP_TEST_CATCHER=127.0.0.1:1025 cargo test -p backbone-email --test smtp_test
//! ```
//!
//! Without the variable the test is skipped. An address that is not this machine is refused, so
//! the test can never reach a real mail server, whatever the shell has set for one.

use backbone_email::{EmailMessage, EmailService, EmailStatus, SmtpConfig, SmtpEmailService};
use std::net::SocketAddr;

const CATCHER: &str = "SMTP_TEST_CATCHER";

/// The catcher's address, when it is one of this machine.
fn local(named: &str) -> Result<SocketAddr, String> {
    let address: SocketAddr = named
        .parse()
        .map_err(|_| format!("{CATCHER} must be an IP address and a port, not {named:?}"))?;
    if address.ip().is_loopback() {
        Ok(address)
    } else {
        Err(format!("{CATCHER} must be on this machine, not {named:?}"))
    }
}

#[tokio::test]
async fn a_mail_reaches_the_local_catcher() {
    let Ok(named) = std::env::var(CATCHER) else {
        eprintln!("skipped: {CATCHER} names no local mail catcher, such as 127.0.0.1:1025");
        return;
    };
    let catcher = local(&named).expect("a local catcher");
    let service = SmtpEmailService::new(SmtpConfig {
        host: catcher.ip().to_string(),
        port: catcher.port(),
        use_tls: false,
        ..SmtpConfig::default()
    })
    .expect("service");

    assert!(service.test_connection().await.expect("a connection"));
    let mail = EmailMessage::builder()
        .from("sender@example.test")
        .to("reader@example.test")
        .subject("A test mail")
        .html("<p>Your code is <strong>123456</strong></p>")
        .text("Your code is 123456")
        .build();
    let report = service.send(mail).await.expect("the catcher takes it");
    assert_eq!(report.status, EmailStatus::Sent);
}

#[test]
fn only_an_address_of_this_machine_is_a_catcher() {
    assert!(local("127.0.0.1:1025").is_ok());
    assert!(local("[::1]:1025").is_ok());
    for elsewhere in ["203.0.113.7:25", "smtp.example.com:465", "0.0.0.0:25", ""] {
        assert!(local(elsewhere).is_err(), "{elsewhere:?}");
    }
}
