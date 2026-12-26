//! The questions of the image that installs a node, with graphics. packaging/iso/install.py starts it without privileges,
//! with the console as its input and a socket as its output, by which both talk. Any failure ends it, and then the
//! questions are asked in text.
#![forbid(unsafe_code)]
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod draw;
mod input;
#[cfg(target_os = "linux")]
mod screen;
mod ui;

#[cfg(target_os = "linux")]
fn main() {
    if let Err(e) = linux::run() {
        eprintln!("oxhive-installer: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("it only runs in the image that installs a node");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
mod linux {
    use crate::{draw::*, input::*, screen::Screen, ui::Ui};
    use fontdue::{Font, FontSettings};
    use std::{
        fs::File,
        io::{BufRead, BufReader, Error, Read, Write},
        os::{fd::AsFd, unix::net::UnixStream},
        path::Path,
        sync::mpsc::{self, RecvTimeoutError},
        thread,
        time::Duration,
    };

    enum Event {
        Heard(String),
        Typed(Vec<u8>),
        Moved([u8; 3]),
        Gone,
    }

    /// The arrow of the mouse, over the rest.
    fn arrow(c: &mut Canvas, m: &Mouse) {
        let (x, y) = (m.x / c.scale, m.y / c.scale);
        for (wide, color) in [(5.0, BACK), (2.0, TEXT)] {
            for (a, b) in [((0.0, 0.0), (0.0, 15.0)), ((0.0, 0.0), (10.5, 10.5)), ((0.0, 15.0), (4.0, 11.0)), ((4.0, 11.0), (10.5, 10.5))] {
                c.line((x + a.0, y + a.1), (x + b.0, y + b.1), wide, color);
            }
        }
    }

    /// The drives by their name and size, without touching them: to know if one came or went.
    fn connected() -> Vec<(String, String)> {
        let other = |n: &str| ["loop", "ram", "zram", "dm-", "nbd", "sr", "fd"].iter().any(|o| n.starts_with(o));
        let all = std::fs::read_dir("/sys/block").into_iter().flatten().flatten();
        let mut all: Vec<_> = all.filter_map(|d| Some((d.file_name().into_string().ok()?, std::fs::read_to_string(d.path().join("size")).ok()?))).filter(|(n, _)| !other(n)).collect();
        all.sort();
        all
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let fonts = std::env::args().nth(1).ok_or("the folder of the letters is needed")?;
        let font = |n: &str| -> Result<Font, Box<dyn std::error::Error>> { Ok(Font::from_bytes(std::fs::read(Path::new(&fonts).join(n))?, FontSettings::default())?) };
        let mut screen = Screen::open(Path::new("/dev/fb0"), Path::new("/sys/class/graphics/fb0"))?;
        let mut canvas = Canvas::new(screen.width, screen.height, [font("regular")?, font("strong")?]).ok_or("the screen is too small")?;
        let mut keyboard = File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        let mut talk = UnixStream::from(std::io::stdout().as_fd().try_clone_to_owned()?);

        let (send, events) = mpsc::channel();
        let (heard, typed, moved) = (send.clone(), send.clone(), send);
        let from = BufReader::new(talk.try_clone()?);
        thread::spawn(move || {
            for l in from.lines().map_while(Result::ok) {
                if heard.send(Event::Heard(l)).is_err() {
                    return;
                }
            }
            let _ = heard.send(Event::Gone);
        });
        thread::spawn(move || {
            let mut b = [0; 256];
            while let Ok(n @ 1..) = keyboard.read(&mut b) {
                if typed.send(Event::Typed(b[..n].to_vec())).is_err() {
                    return;
                }
            }
            let _ = typed.send(Event::Gone);
        });
        // Without a mouse it goes on.
        if let Ok(mut mice) = File::open("/dev/input/mice") {
            thread::spawn(move || {
                let mut b = [0; 3];
                while mice.read_exact(&mut b).is_ok() && moved.send(Event::Moved(b)).is_ok() {}
            });
        }

        let mut ui = Ui::new();
        let mut mouse = Mouse { x: canvas.width as f32 / 2.0, y: canvas.height as f32 / 2.0, down: false };
        let (mut seen, mut told, mut half, mut drives) = (false, None, vec![], connected());
        loop {
            for v in ui.out.drain(..) {
                let mut line = serde_json::to_vec(&v)?;
                line.push(b'\n');
                talk.write_all(&line)?;
            }
            if ui.over {
                return Ok(());
            }
            ui.draw(&mut canvas);
            if seen {
                arrow(&mut canvas, &mouse);
            }
            screen.show(&canvas.pixels)?;
            if let Some(page) = ui.questions().filter(|p| told != Some(*p)) {
                told = Some(page);
                ui.shown(page);
                continue;
            }
            // All that has come is done before drawing again.
            let mut event = loop {
                match events.recv_timeout(Duration::from_secs(2)) {
                    Ok(e) => break Some(e),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(e) => return Err(e.into()),
                }
                let now = connected();
                if now != drives {
                    drives = now;
                    ui.drives_changed();
                    break None;
                }
            };
            while let Some(e) = event {
                match e {
                    Event::Heard(l) => ui.heard(serde_json::from_str(&l)?)?,
                    Event::Typed(b) => {
                        half.extend(b);
                        keys(&mut half).into_iter().for_each(|k| ui.key(k));
                    }
                    Event::Moved(b) => {
                        seen = true;
                        if mouse.moved(b, canvas.width, canvas.height) {
                            ui.click(mouse.x / canvas.scale, mouse.y / canvas.scale);
                        }
                    }
                    Event::Gone => return Err(Error::other("whoever installs has ended").into()),
                }
                event = events.try_recv().ok();
            }
        }
    }
}
