//! Passwords that somebody types, without showing them. From a pipe or a file, the first line is taken as it comes.

use anyhow::{Context, Result, ensure};
use std::io::IsTerminal;

async fn line() -> Result<String> {
    let mut l = String::new();
    let (read, mut l) = tokio::task::spawn_blocking(move || std::io::stdin().read_line(&mut l).map(|n| (n, l))).await??;
    l.truncate(l.trim_end_matches(['\r', '\n']).len());
    ensure!(read > 0, "no password came");
    Ok(l)
}

/// Asked for again if `twice`, because nobody sees what they type.
pub async fn secret(what: &str, twice: bool) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        eprintln!("{what}: read from the standard input, which is not a terminal");
        return line().await;
    }
    let ask = async {
        eprint!("{what}: ");
        let p = line().await?;
        if twice {
            eprint!("{what}, again: ");
            ensure!(line().await? == p, "the two are not the same; nothing has been done");
        }
        Ok(p)
    };
    #[cfg(unix)]
    return hidden(ask).await;
    #[cfg(not(unix))]
    {
        eprintln!("What you type will be visible.");
        ask.await
    }
}

#[cfg(unix)]
async fn hidden(ask: impl Future<Output = Result<String>>) -> Result<String> {
    use rustix::{process::Signal, termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcsetattr}};
    use tokio::signal::unix::{SignalKind, signal};

    struct Shown(Termios);
    impl Drop for Shown {
        fn drop(&mut self) {
            // What was typed and not read would go to the shell.
            let _ = tcsetattr(std::io::stdin(), OptionalActions::Flush, &self.0);
        }
    }

    // Before the echo is off: any of them would leave the terminal like that.
    let mut int = signal(SignalKind::interrupt())?;
    let mut quit = signal(SignalKind::quit())?;
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    // Ctrl+Z does nothing while it is taken.
    let _stop = signal(SignalKind::from_raw(Signal::TSTP.as_raw()))?;

    let shown = Shown(tcgetattr(std::io::stdin()).context("cannot read how the terminal is")?);
    let mut quiet = shown.0.clone();
    quiet.local_modes.remove(LocalModes::ECHO);
    quiet.local_modes.insert(LocalModes::ECHONL);
    tcsetattr(std::io::stdin(), OptionalActions::Flush, &quiet).context("cannot stop the terminal from showing the password")?;
    let by = tokio::select! {
        p = ask => return p,
        _ = int.recv() => Signal::INT,
        _ = quit.recv() => Signal::QUIT,
        _ = term.recv() => Signal::TERM,
        _ = hup.recv() => Signal::HUP,
    };
    drop(shown);
    eprintln!();
    // The thread that reads would keep the program waiting.
    std::process::exit(128 + by.as_raw());
}
