//! Alerts to the owner's Telegram chat through the Bot API, for the alerts
//! that must not wait for Grafana: the Safe's (`lpbot watch-safe`) and the
//! watchdog's. The bot's token and the chat id are the ones Grafana's
//! alerting reads on the node, `TELEGRAM_BOT_TOKEN` and `TELEGRAM_CHAT_ID`
//! (`deploy/.env.example`, `deploy/RUNBOOK.md`, "Alerts on Telegram"). The
//! token is never printed: errors leave it out.
//!
//! A message that cannot be sent waits in an [`Outbox`] and is tried again
//! at the next step; the alert itself is already in its JSON-lines record.

use std::collections::VecDeque;
use std::time::Duration;

use serde_json::{json, Value};

/// The environment variables, as Grafana's alerting names them.
pub const TOKEN_VAR: &str = "TELEGRAM_BOT_TOKEN";
pub const CHAT_VAR: &str = "TELEGRAM_CHAT_ID";

/// Telegram's limit on a message is 4,096 characters.
const MAX_CHARS: usize = 4_000;

pub struct Telegram {
    api: String,
    token: String,
    chat_id: String,
    agent: ureq::Agent,
    /// Tries per message, the first included.
    tries: u32,
    /// The wait before the second try; doubled after each.
    pause: Duration,
}

impl std::fmt::Debug for Telegram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Telegram(chat {})", self.chat_id)
    }
}

impl Telegram {
    /// From `TELEGRAM_BOT_TOKEN` and `TELEGRAM_CHAT_ID`: `None` when neither
    /// is set, an error naming the one missing when only one is.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let read = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        Self::from_values(read(TOKEN_VAR), read(CHAT_VAR))
    }

    fn from_values(token: Option<String>, chat: Option<String>) -> anyhow::Result<Option<Self>> {
        match (token, chat) {
            (None, None) => Ok(None),
            (Some(token), Some(chat)) => Ok(Some(Self::new(
                "https://api.telegram.org",
                token.trim(),
                chat.trim(),
            ))),
            (Some(_), None) => anyhow::bail!(
                "{TOKEN_VAR} is set but {CHAT_VAR} is not: set both (deploy/.env on the node) or \
                 neither"
            ),
            (None, Some(_)) => anyhow::bail!(
                "{CHAT_VAR} is set but {TOKEN_VAR} is not: set both (deploy/.env on the node) or \
                 neither"
            ),
        }
    }

    pub fn new(api: &str, token: &str, chat_id: &str) -> Self {
        Self {
            api: api.trim_end_matches('/').to_string(),
            token: token.to_string(),
            chat_id: chat_id.to_string(),
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(15))
                .build(),
            tries: 3,
            pause: Duration::from_secs(1),
        }
    }

    /// Fewer tries or a shorter wait, for tests.
    #[cfg(test)]
    pub fn with_retries(mut self, tries: u32, pause: Duration) -> Self {
        self.tries = tries.max(1);
        self.pause = pause;
        self
    }

    fn scrub(&self, text: String) -> String {
        if self.token.is_empty() {
            text
        } else {
            text.replace(&self.token, "<token>")
        }
    }

    /// Sends `text`, trying again on a network failure, a 5xx answer or a
    /// 429 (after the wait Telegram asks for, at most 30 s). Any other
    /// refusal is not tried again: it says what Telegram answered.
    pub fn send(&self, text: &str) -> Result<(), String> {
        let text: String = text.chars().take(MAX_CHARS).collect();
        let url = format!("{}/bot{}/sendMessage", self.api, self.token);
        let body = json!({
            "chat_id": self.chat_id,
            "text": text,
            "disable_web_page_preview": true,
        });
        let mut pause = self.pause;
        let mut last = String::new();
        for attempt in 1..=self.tries {
            let wait = match self.agent.post(&url).send_json(body.clone()) {
                Ok(_) => return Ok(()),
                Err(ureq::Error::Status(code, response)) => {
                    let answer: Value = response.into_json().unwrap_or(Value::Null);
                    let said = answer["description"].as_str().unwrap_or("no description");
                    last = self.scrub(format!("Telegram answered {code}: {said}"));
                    if code == 429 {
                        let after = answer["parameters"]["retry_after"].as_u64().unwrap_or(1);
                        Duration::from_secs(after.min(30))
                    } else if code >= 500 {
                        pause
                    } else {
                        return Err(format!(
                            "{last}; check {TOKEN_VAR} and {CHAT_VAR}, and that the bot may \
                             write to the chat"
                        ));
                    }
                }
                Err(ureq::Error::Transport(t)) => {
                    last = self.scrub(format!(
                        "Telegram could not be reached ({}{})",
                        t.kind(),
                        t.message().map(|m| format!(": {m}")).unwrap_or_default()
                    ));
                    pause
                }
            };
            if attempt < self.tries {
                std::thread::sleep(wait);
                pause *= 2;
            }
        }
        Err(last)
    }
}

/// Messages not sent yet, oldest first.
#[derive(Debug, Default)]
pub struct Outbox {
    pending: VecDeque<String>,
}

impl Outbox {
    pub fn push(&mut self, text: String) {
        self.pending.push_back(text);
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Sends what waits, in order, stopping at the first that fails (it
    /// stays first). Without Telegram nothing is sent and nothing kept.
    /// Returns how many were sent, and the failure if one stopped it.
    pub fn flush(&mut self, telegram: Option<&Telegram>) -> (usize, Option<String>) {
        let Some(telegram) = telegram else {
            self.pending.clear();
            return (0, None);
        };
        let mut sent = 0;
        while let Some(text) = self.pending.front() {
            match telegram.send(text) {
                Ok(()) => {
                    self.pending.pop_front();
                    sent += 1;
                }
                Err(e) => return (sent, Some(e)),
            }
        }
        (sent, None)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A stand-in for the Bot API on a local port: records each request's
    /// path and body and answers from a script, then 200.
    pub(crate) struct MockApi {
        pub url: String,
        pub requests: Arc<Mutex<Vec<(String, Value)>>>,
    }

    impl MockApi {
        pub(crate) fn start(script: Vec<(u16, String)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&requests);
            let script = Arc::new(Mutex::new(VecDeque::from(script)));
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream);
                    let mut first = String::new();
                    reader.read_line(&mut first).unwrap();
                    let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        let line = line.trim_end();
                        if line.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("content-length") {
                                length = v.trim().parse().unwrap();
                            }
                        }
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    seen.lock()
                        .unwrap()
                        .push((path, serde_json::from_slice(&body).unwrap_or(Value::Null)));
                    let (status, reply) = script
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or((200, r#"{"ok":true,"result":{}}"#.into()));
                    let mut stream = reader.into_inner();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: \
                         {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                }
            });
            Self { url, requests }
        }
    }

    #[test]
    fn a_message_goes_to_the_bots_send_message_for_the_chat() {
        let api = MockApi::start(Vec::new());
        let telegram = Telegram::new(&api.url, "123:SECRET", "-42");
        telegram.send("hello").unwrap();
        let requests = api.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, "/bot123:SECRET/sendMessage");
        assert_eq!(requests[0].1["chat_id"], "-42");
        assert_eq!(requests[0].1["text"], "hello");
        assert!(!format!("{telegram:?}").contains("SECRET"));
    }

    #[test]
    fn it_tries_again_after_a_5xx_or_a_429_and_not_after_a_refusal() {
        let api = MockApi::start(vec![
            (502, r#"{"ok":false,"description":"Bad Gateway"}"#.into()),
            (
                429,
                r#"{"ok":false,"description":"Too Many Requests","parameters":{"retry_after":0}}"#
                    .into(),
            ),
        ]);
        let telegram = Telegram::new(&api.url, "123:SECRET", "-42").with_retries(3, Duration::ZERO);
        telegram.send("third time").unwrap();
        assert_eq!(api.requests.lock().unwrap().len(), 3);

        let api = MockApi::start(vec![(
            403,
            r#"{"ok":false,"description":"Forbidden: bot was blocked by the user"}"#.into(),
        )]);
        let telegram = Telegram::new(&api.url, "123:SECRET", "-42").with_retries(3, Duration::ZERO);
        let error = telegram.send("blocked").unwrap_err();
        assert!(
            error.contains("403") && error.contains("blocked"),
            "{error}"
        );
        assert!(!error.contains("SECRET"), "{error}");
        assert_eq!(api.requests.lock().unwrap().len(), 1, "a refusal is final");
    }

    #[test]
    fn an_unreachable_api_fails_without_showing_the_token() {
        // A port nothing listens on.
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", free.local_addr().unwrap());
        drop(free);
        let telegram = Telegram::new(&url, "123:SECRET", "-42").with_retries(2, Duration::ZERO);
        let error = telegram.send("lost").unwrap_err();
        assert!(error.contains("could not be reached"), "{error}");
        assert!(!error.contains("SECRET"), "{error}");
    }

    #[test]
    fn what_cannot_be_sent_waits_in_order_for_the_next_try() {
        let api = MockApi::start(vec![
            (500, "{}".into()),
            (500, "{}".into()),
            (500, "{}".into()),
        ]);
        let telegram = Telegram::new(&api.url, "t", "c").with_retries(1, Duration::ZERO);
        let mut outbox = Outbox::default();
        outbox.push("first".into());
        outbox.push("second".into());
        let (sent, failed) = outbox.flush(Some(&telegram));
        assert_eq!((sent, outbox.len()), (0, 2));
        assert!(failed.is_some());
        // Still failing, then the API answers.
        outbox.flush(Some(&telegram));
        outbox.flush(Some(&telegram));
        let (sent, failed) = outbox.flush(Some(&telegram));
        assert_eq!((sent, failed), (2, None));
        assert!(outbox.is_empty());
        let texts: Vec<Value> = api
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|(_, body)| body["text"].clone())
            .collect();
        assert_eq!(texts[3..], [json!("first"), json!("second")]);
        // Without Telegram the outbox keeps nothing.
        outbox.push("x".into());
        assert_eq!(outbox.flush(None), (0, None));
        assert!(outbox.is_empty());
    }

    #[test]
    fn both_variables_or_neither() {
        assert!(Telegram::from_values(None, None).unwrap().is_none());
        assert!(Telegram::from_values(Some("t".into()), Some("c".into()))
            .unwrap()
            .is_some());
        let error = Telegram::from_values(Some("t".into()), None).unwrap_err();
        assert!(error.to_string().contains(CHAT_VAR), "{error}");
        let error = Telegram::from_values(None, Some("c".into())).unwrap_err();
        assert!(error.to_string().contains(TOKEN_VAR), "{error}");
    }
}
