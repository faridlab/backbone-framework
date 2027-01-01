//! The configured name is the one the server is greeted with.

#[allow(dead_code)] // each test file uses its own part of the fake server
mod support;

use backbone_email::{EmailProviderConfig, EmailService, SmtpConfig, SmtpEmailService};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use support::{config, message};

/// The greeting line a send opens with.
async fn greeting(hello_name: Option<&str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    let heard = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a client");
        stream.write_all(b"220 ready\r\n").expect("a greeting");
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).expect("a line");
        line.trim_end().to_string()
    });
    let settings = SmtpConfig {
        hello_name: hello_name.map(str::to_string),
        ..config(port, 5)
    };
    let service = SmtpEmailService::new(settings).expect("service");
    service.send(message()).await.expect_err("it hangs up");
    heard.join().expect("the server")
}

#[tokio::test]
async fn the_server_is_greeted_with_the_configured_name() {
    assert_eq!(
        greeting(Some("mail.shop.test")).await,
        "EHLO mail.shop.test"
    );
}

#[tokio::test]
async fn no_name_and_an_empty_name_leave_the_greeting_to_the_mail_library() {
    let none = greeting(None).await;
    assert!(none.starts_with("EHLO ") && none.len() > 5, "{none}");
    assert_eq!(greeting(Some("")).await, none);
}

#[test]
fn a_name_that_could_carry_a_second_command_is_refused() {
    for name in ["shop.test\r\nMAIL FROM:<x@y.test>", "shop test"] {
        let settings = SmtpConfig {
            hello_name: Some(name.to_string()),
            ..config(2525, 5)
        };
        assert!(settings.validate().is_err(), "{name:?}");
    }
}
