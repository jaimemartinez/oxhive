//! Our own tools in an Android: they are sent through the console of its shell and started there each
//! time that they are not found, because there is nothing to install them with. The source is in
//! `packaging/phone`, and from then on they speak as those of the other systems (`tools`).
//!
//! That shell is the one that Android gives to whoever develops for it, not its administrator, and only
//! the node reaches it. What comes from it is of the guest: it is never believed, only waited for.

use sha2::{Digest, Sha256};
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

const DEX: &[u8] = include_bytes!("phone/phone.dex");
/// The first settings, which are only applied once.
const BEGIN: &str = include_str!("phone/begin.sh");
const HERE: &str = "OXHIVE-PHONE-1";
/// Without its editor of lines and without the echo, what is sent does not come back. No question is taken for its answer: there it is not expanded.
const ASK: &str = "\nset +o emacs +o vi; stty -echo; export TMPDIR=/data/local/tmp; echo READY-$(getprop sys.boot_completed)\n";
/// Longer than any chunk: tools that were there already take it for something strange, and leave.
const STALE: usize = 2100;
/// Of one line, from its end: a shell without echo that is given many empty lines puts all its prompts in one, and the answer after them.
const MAX_LINE: usize = 4096;
const PAUSE: Duration = Duration::from_secs(1);

/// Waits until the system has started and leaves the tools running. It only fails if the console closes.
pub async fn begin(r: &mut (impl AsyncBufRead + Unpin), w: &mut (impl AsyncWrite + Unpin)) -> Result<()> {
    loop {
        match once(r, w).await {
            Err(e) if e.kind() != ErrorKind::TimedOut => return Err(e),
            Ok(true) => return Ok(()),
            _ => tokio::time::sleep(PAUSE).await,
        }
    }
}

async fn once(r: &mut (impl AsyncBufRead + Unpin), w: &mut (impl AsyncWrite + Unpin)) -> Result<bool> {
    w_all(w, &[b'\n'; STALE]).await?;
    if !asks(r, w, ASK, "READY-1", 5).await? {
        return Ok(false);
    }
    let sum: String = Sha256::digest(DEX).iter().map(|b| format!("{b:02x}")).collect();
    let mut send = String::from("base64 -d >/data/local/tmp/oxhive.dex <<'E'\n");
    for line in DEX.chunks(57) {
        use base64::{Engine, engine::general_purpose::STANDARD};
        send.push_str(&STANDARD.encode(line));
        send.push('\n');
    }
    send.push_str("E\necho SENT-$(sha256sum </data/local/tmp/oxhive.dex)\n");
    if !asks(r, w, &send, &format!("SENT-{sum}"), 60).await? || !asks(r, w, &format!("{BEGIN}\necho BEGUN-$?\n"), "BEGUN-", 120).await? {
        return Ok(false);
    }
    // From here on every byte passes as it is, until they end.
    let run = "stty raw -echo; CLASSPATH=/data/local/tmp/oxhive.dex app_process / Phone 2>/data/local/tmp/oxhive.log; stty sane\n";
    asks(r, w, run, HERE, 30).await
}

async fn w_all(w: &mut (impl AsyncWrite + Unpin), b: &[u8]) -> Result<()> {
    timeout(Duration::from_secs(10), w.write_all(b)).await.map_err(|_| Error::from(ErrorKind::TimedOut))?
}

/// Whether a line with `answer` came in time. Nothing after that line is taken.
async fn asks(r: &mut (impl AsyncBufRead + Unpin), w: &mut (impl AsyncWrite + Unpin), send: &str, answer: &str, seconds: u64) -> Result<bool> {
    let hears = async {
        loop {
            if line(r).await?.windows(answer.len()).any(|s| s == answer.as_bytes()) {
                return Ok(true);
            }
        }
    };
    // It is read while it is written: one that is not read does not read either.
    let both = async {
        let (_, heard) = tokio::try_join!(w.write_all(send.as_bytes()), hears)?;
        Ok(heard)
    };
    timeout(Duration::from_secs(seconds), both).await.unwrap_or(Ok(false))
}

/// The next one, or only its end if it does not fit.
async fn line(r: &mut (impl AsyncBufRead + Unpin)) -> Result<Vec<u8>> {
    let mut out = vec![];
    loop {
        let b = r.fill_buf().await?;
        if b.is_empty() {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let end = b.iter().position(|b| *b == b'\n');
        let took = end.unwrap_or(b.len());
        out.extend_from_slice(&b[..took]);
        out.drain(..out.len().saturating_sub(MAX_LINE));
        r.consume(took + end.is_some() as usize);
        if end.is_some() {
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, BufReader, duplex, split};

    /// What a shell answers to each line that asks something, with a system that is ready the second time.
    async fn shell(io: tokio::io::DuplexStream, good: bool) {
        let (r, mut w) = split(io);
        let (mut r, mut ready, mut dex) = (BufReader::new(r), 0, vec![]);
        loop {
            let Ok(l) = line(&mut r).await else { return };
            let l = String::from_utf8(l).unwrap();
            // Without echo there is nothing between one prompt and the next.
            if l.is_empty() {
                w.write_all(b"console:/ $ ").await.unwrap();
                continue;
            }
            let say = if l.contains("echo READY-") {
                ready += 1;
                if ready == 1 { "stty -echo; echo READY-$(getprop)\r\nREADY-\r\n".to_string() } else { "console:/ $ READY-1\r\n".into() }
            } else if l.starts_with("echo SENT-") {
                let sum: String = Sha256::digest(if good { &dex[..] } else { b"cut" }).iter().map(|b| format!("{b:02x}")).collect();
                format!("SENT-{sum}  -\r\n")
            } else if l.starts_with("echo BEGUN-") {
                "BEGUN-0\r\n".into()
            } else if l.contains("app_process") {
                w.write_all(b"OXHIVE-PHONE-1\n\x01\0\0\0rest").await.unwrap();
                return;
            } else {
                use base64::{Engine, engine::general_purpose::STANDARD};
                if !l.contains(' ') && l != "E" && l != "fi" {
                    dex.extend(STANDARD.decode(&l).unwrap_or_default());
                }
                continue;
            };
            w.write_all(say.as_bytes()).await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_tools_start_when_the_system_has_and_nothing_of_what_they_say_is_lost() {
        let (ours, theirs) = duplex(64 << 10);
        tokio::spawn(shell(theirs, true));
        let (r, mut w) = split(ours);
        let mut r = BufReader::new(r);
        begin(&mut r, &mut w).await.unwrap();
        let mut rest = [0; 8];
        r.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"\x01\0\0\0rest");
    }

    #[tokio::test(start_paused = true)]
    async fn what_arrives_damaged_is_not_run_and_a_console_that_closes_ends_it() {
        let (ours, theirs) = duplex(64 << 10);
        tokio::spawn(shell(theirs, false));
        let (r, mut w) = split(ours);
        let mut r = BufReader::new(r);
        assert!(timeout(Duration::from_secs(600), begin(&mut r, &mut w)).await.is_err(), "it goes on trying");
        let (ours, theirs) = duplex(64 << 10);
        drop(theirs);
        let (r, mut w) = split(ours);
        assert!(begin(&mut BufReader::new(r), &mut w).await.is_err());
    }

    #[tokio::test]
    async fn a_line_without_end_takes_no_memory() {
        let mut long = vec![b'x'; 1 << 20];
        long.extend(b"\nnext\n");
        let mut r = BufReader::new(&long[..]);
        assert_eq!(line(&mut r).await.unwrap().len(), MAX_LINE);
        // The answer of a shell that had many empty lines to answer first.
        let late = ["console:/ $ ".repeat(STALE), "READY-1\r\n".into()].concat();
        assert!(line(&mut late.as_bytes()).await.unwrap().ends_with(b"READY-1\r"));
        assert_eq!(line(&mut r).await.unwrap(), b"next");
    }
}
