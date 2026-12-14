//! A bounded loopback model. No application protocol is implemented here.
use super::Result;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

pub(super) async fn serve(
    listener: &TcpListener,
    mut reply: impl FnMut(&Value) -> Result<(Value, &'static str)>,
) -> Result<()> {
    loop {
        let (mut stream, peer) = listener.accept().await?;
        assert!(peer.ip().is_loopback());
        let request = read(&mut stream).await?;
        assert_eq!(
            request.get("model").and_then(Value::as_str),
            Some("replayed")
        );
        let (delta, reason) = reply(&request)?;
        let mut body = String::new();
        for (chunk, finish) in [
            (json!({"role":"assistant"}), None),
            (delta, None),
            (json!({}), Some(reason)),
        ] {
            let event = json!({"id":"fixture","object":"chat.completion.chunk","created":1,
                "model":"replayed","choices":[{"index":0,"delta":chunk,"finish_reason":finish}]});
            body.push_str("data: ");
            body.push_str(&event.to_string());
            body.push_str("\n\n");
        }
        body.push_str("data: [DONE]\n\n");
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(body.as_bytes()).await?;
        stream.shutdown().await?;
    }
}

async fn read(stream: &mut TcpStream) -> Result<Value> {
    let mut reader = BufReader::new(stream.take(512 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    assert_eq!(line, "POST /v1/chat/completions HTTP/1.1\r\n");
    let mut size = None;
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Err("truncated fixture POST".into());
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            assert!(!name.eq_ignore_ascii_case("authorization"));
            if name.eq_ignore_ascii_case("content-length") {
                assert!(size.replace(value.trim().parse::<usize>()?).is_none());
            }
        }
    }
    let len = size.ok_or("missing content length")?;
    assert!(len <= 384 * 1024);
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}
