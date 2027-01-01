//! A fake SMTP server for the tests: it speaks just enough of the protocol for one mail, and can
//! be told to misbehave.

use backbone_email::{EmailAddress, EmailMessage, SmtpConfig};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

/// How the fake server treats a client.
#[derive(Clone, Copy)]
pub enum Server {
    /// Takes every mail.
    Accepts,
    /// Answers `RCPT TO` with this line.
    RefusesRecipient(&'static str),
    /// Takes the connection and never says a word.
    Silent,
    /// Sends one byte of its greeting every 100 ms for five seconds, so no single read ever waits
    /// long.
    Drips,
}

/// Start a server on a free local port and answer the port. Its threads end with the test process.
pub fn start(server: Server) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the fake server");
    let port = listener.local_addr().expect("local address").port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || match server {
                Server::Silent => hold(&stream),
                Server::Drips => drip(stream),
                Server::Accepts => serve(stream, "250 ok"),
                Server::RefusesRecipient(reply) => serve(stream, reply),
            });
        }
    });
    port
}

/// Keep the connection open until the client closes it.
fn hold(stream: &TcpStream) {
    let mut line = String::new();
    while matches!(BufReader::new(stream).read_line(&mut line), Ok(n) if n > 0) {}
}

fn drip(mut stream: TcpStream) {
    for _ in 0..50 {
        if stream.write_all(b"2").is_err() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn serve(stream: TcpStream, rcpt_reply: &str) {
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut say = move |line: &str| out.write_all(format!("{line}\r\n").as_bytes()).is_ok();
    let mut in_data = false;
    if !say("220 fake ESMTP") {
        return;
    }
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let verb = line.get(..4).unwrap_or_default().to_ascii_uppercase();
        let said = match (in_data, verb.as_str()) {
            (true, _) if line == "." => {
                in_data = false;
                say("250 queued")
            }
            (true, _) => true,
            (_, "EHLO") => say("250-fake\r\n250-8BITMIME\r\n250 AUTH PLAIN"),
            (_, "AUTH") => say("235 signed in"),
            (_, "RCPT") => say(rcpt_reply),
            (_, "DATA") => {
                in_data = true;
                say("354 go ahead")
            }
            _ => say("250 ok"),
        };
        if !said {
            return;
        }
    }
}

/// Plain-text settings for the fake server, with `timeout` seconds for each step.
pub fn config(port: u16, timeout: u64) -> SmtpConfig {
    SmtpConfig {
        host: "127.0.0.1".to_string(),
        port,
        username: Some("mailbox-owner@sender.test".to_string()),
        password: Some("a-mail-password".to_string()),
        use_tls: false,
        use_ssl: false,
        timeout,
        hello_name: None,
    }
}

/// A mail with something personal in every place a log line could take it from.
pub fn message() -> EmailMessage {
    EmailMessage::builder()
        .from(EmailAddress::with_name("shop@sender.test", "Toko Melati"))
        .to(EmailAddress::with_name(
            "siti.rahma@reader.test",
            "Siti Rahma",
        ))
        .subject("Your code is ready")
        .text("The code is 482913")
        .build()
}
