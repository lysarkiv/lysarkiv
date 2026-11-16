//! The control channel's socket side (#30): a listener on 127.0.0.1 whose
//! connections send one JSON request per line and read one JSON response
//! per line, in order. Each request is handed to the UI thread, and a
//! connection never waits longer than the request's timeout plus a short
//! grace period, so a stuck UI thread cannot hang a client.
//!
//! Request: `{"id": 1, "token": "...", "method": "ui.inspect", "params": {}}`.
//! Response: `{"id": 1, "ok": true, "result": ...}` or
//! `{"id": 1, "ok": false, "error": "..."}`.

use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde_json::{Value, json};

/// Longest request line accepted; a longer one closes the connection.
const MAX_LINE: u64 = 1 << 20;
const MAX_CONNECTIONS: usize = 4;
/// A request's `timeout_ms` defaults to this and is capped at the maximum.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TIMEOUT: Duration = Duration::from_secs(300);
/// How much longer than its timeout a connection waits for the UI thread.
const GRACE: Duration = Duration::from_secs(5);

pub type Outcome = Result<Value, String>;

/// One request for the UI thread, answered through `reply`.
pub struct Request {
    pub method: String,
    pub params: Value,
    /// How long the method may take before it answers with an error.
    pub timeout: Duration,
    pub reply: mpsc::Sender<Outcome>,
}

pub type Dispatch = Arc<dyn Fn(Request) + Send + Sync>;

/// Serves `listener` on background threads until the process ends.
pub fn spawn(listener: TcpListener, token: String, dispatch: Dispatch) -> std::io::Result<()> {
    let connections = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("control-listener".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                if connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    connections.fetch_sub(1, Ordering::SeqCst);
                    let refusal = failure(Value::Null, "too many control connections".into());
                    let _ = writeln!(&stream, "{refusal}");
                    continue;
                }
                let token = token.clone();
                let dispatch = Arc::clone(&dispatch);
                let count = Arc::clone(&connections);
                let spawned = std::thread::Builder::new()
                    .name("control-connection".into())
                    .spawn(move || {
                        serve(stream, &token, dispatch.as_ref());
                        count.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    connections.fetch_sub(1, Ordering::SeqCst);
                }
            }
        })?;
    Ok(())
}

fn serve(stream: TcpStream, token: &str, dispatch: &(dyn Fn(Request) + Send + Sync)) {
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let mut writer = BufWriter::new(writer);
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        match (&mut reader).take(MAX_LINE + 1).read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if line.len() as u64 > MAX_LINE {
            let refusal = failure(Value::Null, "request line too long".into());
            let _ = writeln!(writer, "{refusal}").and_then(|()| writer.flush());
            return;
        }
        if line.trim().is_empty() {
            continue;
        }
        let response = answer(&line, token, dispatch);
        if writeln!(writer, "{response}")
            .and_then(|()| writer.flush())
            .is_err()
        {
            return;
        }
    }
}

/// The response to one request line.
pub fn answer(line: &str, token: &str, dispatch: &(dyn Fn(Request) + Send + Sync)) -> Value {
    let request: Value = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(error) => return failure(Value::Null, format!("invalid JSON: {error}")),
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let authorised = request
        .get("token")
        .and_then(Value::as_str)
        .is_some_and(|given| same(given.as_bytes(), token.as_bytes()));
    if !authorised {
        return failure(id, "missing or wrong token (see control.json)".into());
    }
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return failure(id, "missing method".into());
    };
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return failure(id, "params must be an object".into());
    }
    let timeout = timeout_of(&params);
    let (reply, outcome) = mpsc::channel();
    dispatch(Request {
        method: method.to_string(),
        params,
        timeout,
        reply,
    });
    match outcome.recv_timeout(timeout + GRACE) {
        Ok(Ok(result)) => json!({ "id": id, "ok": true, "result": result }),
        Ok(Err(error)) => failure(id, error),
        Err(RecvTimeoutError::Timeout) => failure(
            id,
            format!(
                "the UI thread did not answer within {} ms",
                (timeout + GRACE).as_millis()
            ),
        ),
        Err(RecvTimeoutError::Disconnected) => {
            failure(id, "the app dropped the request (is it closing?)".into())
        }
    }
}

/// The request's `timeout_ms`, defaulted and capped.
pub fn timeout_of(params: &Value) -> Duration {
    params
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_TIMEOUT, Duration::from_millis)
        .min(MAX_TIMEOUT)
}

fn failure(id: Value, error: String) -> Value {
    json!({ "id": id, "ok": false, "error": error })
}

/// Compares without stopping at the first difference.
fn same(given: &[u8], expected: &[u8]) -> bool {
    given.len() == expected.len()
        && given
            .iter()
            .zip(expected)
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn echo() -> Dispatch {
        Arc::new(|request: Request| {
            let outcome = match request.method.as_str() {
                "echo" => Ok(request.params),
                "silent" => return,
                other => Err(format!("unknown method `{other}`")),
            };
            let _ = request.reply.send(outcome);
        })
    }

    #[test]
    fn requests_need_the_token_a_method_and_object_params() {
        let dispatch = echo();
        let ask = |line: &str| answer(line, "secret", dispatch.as_ref());
        assert_eq!(ask("not json")["ok"], false);
        let wrong = ask(r#"{"id":1,"token":"guess","method":"echo"}"#);
        assert_eq!(
            (wrong["id"].clone(), wrong["ok"].clone()),
            (json!(1), json!(false))
        );
        assert_eq!(
            ask(r#"{"id":2,"token":"secret"}"#)["error"],
            "missing method"
        );
        assert_eq!(
            ask(r#"{"token":"secret","method":"echo","params":[]}"#)["error"],
            "params must be an object"
        );
        let echoed = ask(r#"{"id":"a","token":"secret","method":"echo","params":{"x":1}}"#);
        assert_eq!(
            echoed,
            json!({ "id": "a", "ok": true, "result": { "x": 1 } })
        );
        assert_eq!(
            ask(r#"{"token":"secret","method":"nope"}"#)["error"],
            "unknown method `nope`"
        );
        // A dispatcher that drops the request answers at once.
        assert_eq!(ask(r#"{"token":"secret","method":"silent"}"#)["ok"], false);
    }

    #[test]
    fn timeouts_default_and_are_capped() {
        assert_eq!(timeout_of(&json!({})), DEFAULT_TIMEOUT);
        assert_eq!(
            timeout_of(&json!({ "timeout_ms": 250 })),
            Duration::from_millis(250)
        );
        assert_eq!(timeout_of(&json!({ "timeout_ms": u64::MAX })), MAX_TIMEOUT);
    }

    #[test]
    fn a_loopback_connection_gets_one_response_per_line() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let address = listener.local_addr().expect("address");
        spawn(listener, "secret".into(), echo()).expect("spawn");
        let stream = TcpStream::connect(address).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        let mut writer = stream.try_clone().expect("clone");
        let mut reader = BufReader::new(stream);
        for id in 0..2 {
            writeln!(
                writer,
                r#"{{"id":{id},"token":"secret","method":"echo","params":{{"n":{id}}}}}"#
            )
            .expect("write");
            let mut line = String::new();
            reader.read_line(&mut line).expect("read");
            let response: Value = serde_json::from_str(&line).expect("json");
            assert_eq!(response["result"]["n"], id);
        }
    }
}
