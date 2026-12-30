//! Lets a client that is still sending see the answer. Many only look for it
//! once they have sent everything, and closing the connection on them loses it.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::Response;
use futures::{StreamExt, stream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy)]
pub struct Limits {
    pub bytes: u64,
    pub time: Duration,
}

/// Reads and discards what the handler left of the request body before its
/// answer goes out. At either limit the answer goes out anyway, and the
/// connection closes.
pub async fn drain_before_answer(
    State(limits): State<Limits>,
    request: Request,
    next: Next,
) -> Response {
    let (head, body) = request.into_parts();
    // `Expect: 100-continue`: the client sends nothing until the first read, so
    // without one there is nothing to drain.
    let waits = head.headers.contains_key(header::EXPECT);
    // The body, and whether the handler has read from it.
    let shared = Arc::new(Mutex::new((body.into_data_stream().fuse(), false)));
    let poll = |shared: Arc<Mutex<(stream::Fuse<_>, bool)>>| {
        stream::poll_fn(move |cx| {
            let mut body = shared.lock().expect("reading a body does not panic");
            body.1 = true;
            body.0.poll_next_unpin(cx)
        })
    };
    let request = Request::from_parts(head, Body::from_stream(poll(shared.clone())));
    let response = next.run(request).await;

    let read = shared.lock().expect("reading a body does not panic").1;
    if read || !waits {
        let mut rest = poll(shared);
        let drain = async {
            let mut seen = 0;
            while seen < limits.bytes
                && let Some(Ok(chunk)) = rest.next().await
            {
                seen += chunk.len() as u64;
            }
        };
        // Too slow: answer anyway.
        let _ = tokio::time::timeout(limits.time, drain).await;
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Router, middleware};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const NEVER: Duration = Duration::from_secs(3600);

    /// A connection to a server that refuses everything unread, with the head
    /// of a request with an endless body sent.
    async fn refused(limits: Limits) -> TcpStream {
        let app = Router::new()
            .route("/", post(async || StatusCode::IM_A_TEAPOT))
            .layer(middleware::from_fn_with_state(limits, drain_before_answer));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut c = TcpStream::connect(addr).await.unwrap();
        let head = b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1000000000000\r\n\r\n";
        c.write_all(head).await.unwrap();
        c
    }

    /// The server has closed the connection too once this returns.
    async fn assert_answered(mut c: impl AsyncReadExt + Unpin) {
        let mut answer = String::new();
        let read = c.read_to_string(&mut answer);
        let read = tokio::time::timeout(Duration::from_secs(20), read).await;
        read.expect("still waiting for the upload").unwrap();
        assert!(answer.starts_with("HTTP/1.1 418 "), "{answer}");
    }

    #[tokio::test]
    async fn an_upload_past_the_limit_is_answered() {
        let bytes = 256 * 1024;
        let mut c = refused(Limits { bytes, time: NEVER }).await;
        c.write_all(&vec![0; bytes as usize - 1]).await.unwrap();
        // One byte short, it waits for more.
        let mut early = [0];
        let read = tokio::time::timeout(Duration::from_millis(200), c.read(&mut early)).await;
        assert!(read.is_err(), "answered before the limit");
        c.write_all(&[0]).await.unwrap();
        assert_answered(c).await;
    }

    #[tokio::test]
    async fn a_client_that_stalls_or_trickles_is_answered() {
        let limits = Limits {
            bytes: u64::MAX,
            time: Duration::from_millis(300),
        };
        assert_answered(refused(limits).await).await;

        let (read, mut write) = refused(limits).await.into_split();
        // Each byte arrives well within the limit, which is for all of them.
        let trickle = tokio::spawn(async move {
            while write.write_all(&[0]).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        assert_answered(read).await;
        trickle.abort();
    }
}
