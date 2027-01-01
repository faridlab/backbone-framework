//! A value of this crate that reaches a log line through `{:?}`, or a settings page through
//! serde, names no person, no content and no password.

#[allow(dead_code)] // each test file uses its own part of the fake server
mod support;

use backbone_email::{
    EmailAddress, EmailAttachment, EmailConfig, EmailError, EmailMessage, EmailProviderConfig,
    EmailService, SmtpEmailService,
};
use std::collections::HashMap;
use support::{config, message, start, Server};

const PRIVATE: &[&str] = &[
    "siti",
    "Siti",
    "sender.test",
    "Melati",
    "code",
    "482913",
    "password",
    "resi.pdf",
    "bcc-reader",
];

fn assert_private(text: &str) {
    for private in PRIVATE {
        assert!(!text.contains(private), "{private:?} in {text}");
    }
}

#[test]
fn the_debug_text_of_a_mail_names_nobody_and_holds_no_content() {
    let mut mail = message();
    mail.reply_to = Some(EmailAddress::new("siti.reply@reader.test"));
    mail.recipients.add_bcc("bcc-reader@reader.test".into());
    mail.headers
        .insert("X-Note".to_string(), "for Siti".to_string());
    mail.template_data = Some(HashMap::from([(
        "name".to_string(),
        serde_json::json!("Siti Rahma"),
    )]));
    mail.attachments.push(EmailAttachment::new(
        "resi.pdf",
        "application/pdf",
        b"482913".to_vec(),
    ));

    let text = format!("{mail:?}");
    assert_private(&text);
    assert_private(&format!("{:?}", mail.recipients));
    assert_private(&format!("{:?}", mail.from));
    assert_private(&format!("{:?}", mail.attachments));
    assert!(text.contains(&mail.id), "the mail is still found: {text}");
}

#[test]
fn the_smtp_password_is_in_no_debug_text_and_never_serialized() {
    let smtp = config(2525, 7);
    assert!(!format!("{smtp:?}").contains("a-mail-password"));
    assert!(!format!("{smtp:?}").contains("mailbox-owner"));
    let whole = EmailConfig {
        smtp: Some(smtp.clone()),
        ..EmailConfig::default()
    };
    assert!(!format!("{whole:?}").contains("a-mail-password"));

    let json = smtp.to_json().expect("json");
    assert_eq!(json.get("password"), None, "{json}");
    assert_eq!(json["host"], "127.0.0.1");
}

#[test]
fn a_mail_to_an_address_that_is_none_is_refused_without_repeating_it() {
    let mail = EmailMessage::builder()
        .from("shop@sender.test")
        .to("siti rahma")
        .subject("hello")
        .text("hello")
        .build();
    let refusal = mail.validate().expect_err("not an address");
    assert_eq!(refusal, "Invalid recipient email address");
}

#[tokio::test]
async fn a_refusal_keeps_the_servers_words_in_its_text_and_not_in_its_debug_text() {
    let refusing = Server::RefusesRecipient("550 5.1.1 <siti.rahma@reader.test> unknown");
    let service = SmtpEmailService::new(config(start(refusing), 5)).expect("service");
    let mail = message();
    let id = mail.id.clone();
    let error = service.send(mail).await.expect_err("refused");
    // Hosts read the code out of this text.
    assert_eq!(
        error.to_string(),
        "SMTP send error: permanent error (550): 5.1.1 <siti.rahma@reader.test> unknown"
    );
    let text = format!("{error:?}");
    assert_eq!(text, r#"SmtpSend("permanent error (550)")"#);

    let report = service.get_delivery_status(&id).await.expect("status");
    let text = format!("{:?}", report.expect("a report"));
    assert_private(&text);
    assert!(text.contains("permanent error (550)"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_no_smtp_stays_out_of_the_debug_text() {
    for answer in [
        "garbage <siti.rahma@reader.test> here",
        "550x<siti.rahma@reader.test> unknown",
        "9999 siti.rahma@reader.test",
    ] {
        let port = start(Server::RefusesRecipient(answer));
        let service = SmtpEmailService::new(config(port, 1)).expect("service");
        let error = service.send(message()).await.expect_err("no mail is taken");
        let text = format!("{error:?}");
        assert_private(&text);
        assert!(text.contains("response error"), "{text}");
    }
}

#[test]
fn an_error_without_a_servers_reply_keeps_its_whole_text() {
    let error = EmailError::SmtpSend("Connection error: refused".to_string());
    assert_eq!(
        format!("{error:?}"),
        r#"SmtpSend("Connection error: refused")"#
    );
}
