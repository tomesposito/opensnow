//! A loopback chat/completions server. Only synthetic test data crosses the socket.
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[derive(Default)]
pub struct Log {
    pub requests: Vec<Value>,
    pub authorized: Vec<bool>,
    pending: usize,
    pub peak: usize,
}

pub struct Provider {
    pub log: Arc<Mutex<Log>>,
    pub url: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Provider {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let log = Arc::<Mutex<Log>>::default();
        let state = log.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = state.clone();
                tokio::spawn(async move { handle(stream, state).await });
            }
        });
        Self { log, url, task }
    }

    pub fn form(&self) -> Value {
        json!({"name":"Ticket AI","model":"example","base_url":self.url,"credential":"test-key-59"})
    }

    pub fn count(&self) -> usize {
        self.log.lock().unwrap().requests.len()
    }
}

async fn handle(mut socket: TcpStream, log: Arc<Mutex<Log>>) {
    let mut data = Vec::new();
    let (body, authorized) = loop {
        if socket.read_buf(&mut data).await.unwrap_or(0) == 0 {
            return;
        }
        let Some(end) = data.windows(4).position(|p| p == b"\r\n\r\n") else {
            continue;
        };
        let header = String::from_utf8_lossy(&data[..end]).to_lowercase();
        assert!(header.starts_with("post /v1/chat/completions "));
        let length: usize = header
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        if data.len() >= end + 4 + length {
            let body: Value = serde_json::from_slice(&data[end + 4..]).unwrap();
            break (
                body,
                header
                    .lines()
                    .any(|s| s == "authorization: bearer test-key-59"),
            );
        }
    };
    {
        let mut l = log.lock().unwrap();
        l.requests.push(body.clone());
        l.authorized.push(authorized);
        l.pending += 1;
        l.peak = l.peak.max(l.pending);
    }
    let messages = body["messages"].as_array().unwrap();
    let input = messages.last().unwrap()["content"].as_str().unwrap();
    let instruction = messages[0]["content"].as_str().unwrap();
    let status = match input {
        "401" | "403" | "429" | "500" => input,
        _ => "200",
    };
    let response = if status != "200" || input == "malformed" {
        "private-provider-error test-key-59".to_owned()
    } else {
        let value = match input {
            "outside" => "1.2",
            "bad-label" => "unlisted",
            _ if instruction.starts_with("Rate") => "0.75",
            _ if instruction.starts_with("Classify") => "billing",
            _ if instruction.starts_with("Answer") => "Friday",
            _ if instruction.starts_with("Summarize") => "A short summary",
            _ => "OK",
        };
        let mut result =
            json!({"model":"reported-model","choices":[{"message":{"content":value}}]});
        if input != "omit" {
            result["usage"] = json!({"prompt_tokens":7,"completion_tokens":1});
        }
        result.to_string()
    };
    let delay = if input == "slow" { 16_000 } else { 4 };
    tokio::time::sleep(Duration::from_millis(delay)).await;
    log.lock().unwrap().pending -= 1;
    let wire=format!("HTTP/1.1 {status} Reply\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",response.len());
    let _ = socket.write_all(wire.as_bytes()).await;
}
