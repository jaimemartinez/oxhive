//! What takes long to arrive or to leave: it stops soon after whoever asked for it may no longer do it.

use axum::body::{Body, Bytes, HttpBody};
use hyper::body::{Frame, SizeHint};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

const EACH: Duration = Duration::from_secs(2);
/// What is shorter is over before anybody could change their mind.
const LONG: u64 = 1 << 20;

pub type Still = Arc<dyn Fn() -> bool + Send + Sync>;

struct Going {
    body: Body,
    still: Still,
    next: Instant,
}

/// The same body, which asks now and then. If the answer is no it breaks off, and never looks whole.
pub fn asking(body: Body, still: Still) -> Body {
    if body.size_hint().exact().is_some_and(|n| n <= LONG) {
        return body;
    }
    Body::new(Going { body, still, next: Instant::now() + EACH })
}

impl HttpBody for Going {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        // With what comes and not by the clock: while nothing moves nothing is told.
        let frame = std::task::ready!(Pin::new(&mut self.body).poll_frame(cx));
        if Instant::now() >= self.next {
            if !(self.still)() {
                self.body = Body::empty();
                return Poll::Ready(Some(Err(axum::Error::new(std::io::Error::other("it stopped: whoever asked for it may no longer do it")))));
            }
            self.next = Instant::now() + EACH;
        }
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    #[tokio::test]
    async fn a_download_breaks_off_soon_after_it_is_no_longer_allowed() {
        let may = Arc::new(AtomicBool::new(true));
        let still: Still = {
            let may = may.clone();
            Arc::new(move || may.load(SeqCst))
        };
        let endless = || Body::from_stream(futures_util::stream::repeat_with(|| Ok::<_, std::io::Error>(vec![0u8; 4096])).then(async |c| {
            tokio::time::sleep(Duration::from_millis(50)).await;
            c
        }));
        let mut all = asking(endless(), still.clone()).into_data_stream();
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(2500) {
            all.next().await.unwrap().unwrap();
        }
        may.store(false, SeqCst);
        let end = tokio::time::timeout(Duration::from_secs(4), async { while let Some(Ok(_)) = all.next().await {} }).await;
        assert!(end.is_ok(), "it goes on");
        // What is short is left alone, and its length is still known.
        assert_eq!(asking(Body::from("short"), still).size_hint().exact(), Some(5));
    }
}
