//! The Show stage tiles' polls (plan 260, GPUI CPU): the room's pictures
//! and the host's own camera, asked several times a second on the backend's
//! loopback server. They go through one pooled `reqwest::Client`, so a
//! poller keeps its connection open instead of a connect and a close on
//! every poll (the backend's axum/hyper server keeps HTTP/1.1 connections
//! alive). The answers are read by app-core, as before
//! ([`room_frames::read_poll`], [`camera_background_frames::read_camera_poll`]).

use std::time::Duration;

use anyhow::{Result, bail};
use videorc_app_core::studio::camera_background_frames;
use videorc_app_core::studio::room_frames::{
    self, FrameCursor, FramePoll, MAX_FRAME_BYTES, POLL_DEADLINE, RemoteSource,
};

/// The tiles' HTTP client: loopback only, no proxy, no redirects, a short
/// connect; idle connections are kept a while for the next poll.
pub(crate) fn tile_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(1))
        .pool_idle_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(2)
        .tcp_nodelay(true)
        .build()?)
}

/// One GET on the backend's loopback server: the status, the headers
/// (lowercase names, as reqwest keeps them) and the body. The whole exchange
/// has `deadline`; a body over `max_bytes` is refused, by its length before
/// it is read, and while it is read.
pub(crate) async fn tile_get(
    client: &reqwest::Client,
    port: u16,
    path: &str,
    max_bytes: usize,
    deadline: Duration,
) -> Result<(u16, Vec<(String, String)>, Vec<u8>)> {
    let mut response = client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .header(reqwest::header::ACCEPT, "image/bmp")
        .timeout(deadline)
        .send()
        .await?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
        })
        .collect();
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        bail!("the answer is over {max_bytes} bytes");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > max_bytes {
            bail!("the answer is over {max_bytes} bytes");
        }
        body.extend_from_slice(&chunk);
    }
    Ok((status, headers, body))
}

/// A person's (or the monitor's) latest picture.
pub(super) async fn poll_remote(
    client: &reqwest::Client,
    port: u16,
    token: &str,
    identity: &str,
    source: RemoteSource,
    after: Option<&FrameCursor>,
) -> Result<FramePoll> {
    let path = room_frames::remote_frame_path(token, identity, source, after);
    let (status, headers, body) =
        tile_get(client, port, &path, MAX_FRAME_BYTES, POLL_DEADLINE).await?;
    Ok(room_frames::read_poll(status, &headers, body))
}

/// The host's own camera, from the camera preview's latest frame.
pub(super) async fn poll_own_camera(
    client: &reqwest::Client,
    port: u16,
    token: &str,
    after: Option<&FrameCursor>,
) -> Result<FramePoll> {
    let path = camera_background_frames::camera_frame_path(
        token,
        camera_background_frames::MAX_WIDTH,
        after,
    );
    let (status, headers, body) =
        tile_get(client, port, &path, MAX_FRAME_BYTES, POLL_DEADLINE).await?;
    Ok(camera_background_frames::read_camera_poll(
        status, &headers, body,
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    use videorc_app_core::studio::room_frames::{TilePace, poll_is_live};

    use super::*;

    /// A loopback stand-in for the backend's frame route: answers every
    /// request on every connection with `answer()`, and counts connections.
    async fn frame_server(
        answer: impl Fn() -> Vec<u8> + Send + Sync + 'static,
    ) -> (u16, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let counted = connections.clone();
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut stream = tokio::io::BufReader::new(stream);
                    loop {
                        loop {
                            let mut line = Vec::new();
                            if stream.read_until(b'\n', &mut line).await.unwrap_or(0) == 0 {
                                return;
                            }
                            if line == b"\r\n" {
                                break;
                            }
                        }
                        if stream.get_mut().write_all(&answer()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (port, connections)
    }

    const FRAME: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nx-videorc-frame-generation: g\r\nx-videorc-frame-sequence: 1\r\n\r\nbmp";
    const NO_PICTURE: &[u8] = b"HTTP/1.1 204 No Content\r\nx-videorc-layer-empty: 1\r\n\r\n";

    /// Every poll of a poller rides one kept connection, and its answers read
    /// as the route's dialect.
    #[tokio::test]
    async fn one_connection_carries_every_poll() {
        let turn = Arc::new(AtomicUsize::new(0));
        let (port, connections) = frame_server(move || {
            match turn.fetch_add(1, Ordering::SeqCst) % 3 {
                0 => FRAME,
                1 => NO_PICTURE,
                _ => b"HTTP/1.1 204 No Content\r\n\r\n",
            }
            .to_vec()
        })
        .await;
        let client = tile_client().unwrap();
        let polls = [
            poll_remote(&client, port, "t", "g_ada", RemoteSource::Camera, None).await,
            poll_remote(&client, port, "t", "g_ada", RemoteSource::Camera, None).await,
            poll_own_camera(&client, port, "t", None).await,
        ];
        let polls: Vec<FramePoll> = polls.into_iter().map(Result::unwrap).collect();
        assert!(matches!(polls[0], FramePoll::Frame { ref bmp, .. } if bmp == b"bmp"));
        assert_eq!(polls[1], FramePoll::Empty);
        assert_eq!(polls[2], FramePoll::Unchanged);
        assert_eq!(connections.load(Ordering::SeqCst), 1);
    }

    /// A body past the cap is refused, by its length, before it is read.
    #[tokio::test]
    async fn an_answer_over_the_cap_is_refused() {
        let (port, _) =
            frame_server(|| b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\n\r\n".to_vec()).await;
        let client = tile_client().unwrap();
        let answer = tile_get(&client, port, "/p", 16, Duration::from_secs(2)).await;
        assert!(answer.is_err());
    }

    /// Proof check (`--ignored`, real time): a poller at the tiles' pace, told
    /// "no picture" for two seconds, sees a picture that comes up later
    /// within about half a second, over one connection.
    #[tokio::test]
    #[ignore = "timing proof; run with --ignored"]
    async fn a_picture_after_a_stretch_with_none_is_seen_within_half_a_second() {
        let up = Arc::new(AtomicBool::new(false));
        let serving = up.clone();
        let (port, connections) = frame_server(move || {
            if serving.load(Ordering::SeqCst) {
                FRAME
            } else {
                NO_PICTURE
            }
            .to_vec()
        })
        .await;
        let client = tile_client().unwrap();
        let mut pace = TilePace::default();
        let mut came_up_at = None;
        let started = tokio::time::Instant::now();
        loop {
            let poll = poll_remote(&client, port, "t", "g_ada", RemoteSource::Camera, None)
                .await
                .unwrap();
            if let (FramePoll::Frame { .. }, Some(at)) = (&poll, came_up_at) {
                let seen = tokio::time::Instant::now() - at;
                eprintln!(
                    "tile proof: picture seen {seen:?} after it came up, over {} connection(s)",
                    connections.load(Ordering::SeqCst)
                );
                assert!(seen <= Duration::from_millis(600), "seen after {seen:?}");
                assert_eq!(connections.load(Ordering::SeqCst), 1);
                break;
            }
            pace.after_round(poll_is_live(&poll));
            // Two seconds with no picture (the pace at its cap); it comes up
            // just after a poll, the worst case.
            if came_up_at.is_none() && started.elapsed() >= Duration::from_secs(2) {
                assert_eq!(pace.interval(), Duration::from_millis(500));
                up.store(true, Ordering::SeqCst);
                came_up_at = Some(tokio::time::Instant::now());
            }
            tokio::time::sleep(pace.interval()).await;
        }
    }
}
