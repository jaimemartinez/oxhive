//! How much may be on its way to one browser. What has not arrived cannot be taken back, so a slow
//! network must have little of it: the next picture is then a new one and not an old one that waits.

use super::encode::Want;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const LEAST: usize = 8 << 10;
const MOST: usize = 8 << 20;
const PICTURES: usize = 10;
const REMEMBER: Duration = Duration::from_secs(10);
const WORST: u8 = 25;
const BEST: u8 = 85;
/// Bytes per second that a film may take, however fast the network is, and how many pictures it
/// aims at. Below the worst quality it is the pictures that become fewer, down to one each `SLOWEST`.
const FILM: usize = 500_000;
const FILM_PICTURES: usize = 20;
/// In an Android, where films and games are what it is for: only through a way this short, and while nothing arrives late.
/// The bytes are those of a picture of `POINTS`, and a larger one may take more, up to `LIVELY_MOST`.
const LIVELY: (usize, usize) = (2_000_000, 30);
const POINTS: usize = 1280 * 720;
const LIVELY_MOST: usize = 4_500_000;
const NEAR: Duration = Duration::from_millis(30);
const FILM_WORST: u8 = 35;
const SLOWEST: Duration = Duration::from_millis(80);
/// Who has just touched something waits for nothing. A list that a finger threw goes on by itself this long.
pub const HURRY: Duration = Duration::from_millis(1500);

struct Sent {
    number: u32,
    bytes: usize,
    at: Instant,
    /// How much had arrived in all by then, and when the last of it did.
    before: (u64, Instant),
    /// Nothing was before it on the way.
    alone: bool,
}

pub struct Flow {
    sent: VecDeque<Sent>,
    flying: usize,
    arrived: (u64, Instant),
    /// The last round trips and the bytes per second of each one.
    trips: VecDeque<(Duration, f64)>,
    /// The way without a queue of our own, and when it was measured. If it were the least of the
    /// last ones, a queue would raise it, and it would then allow a longer queue.
    way: Option<(Duration, Instant)>,
    drain: bool,
    quality: u8,
    /// Of what does not stop moving.
    moving: u8,
    /// Until then nothing else is sent, because of a film.
    pause: Option<Instant>,
    touched: Option<Instant>,
    /// The points of its picture, if the machine is an Android.
    pub lively: Option<usize>,
}

impl Flow {
    pub fn new(now: Instant) -> Self {
        Self { sent: VecDeque::new(), flying: 0, arrived: (0, now), trips: VecDeque::new(), way: None, drain: false, quality: 75, moving: 75, pause: None, touched: None, lively: None }
    }

    pub fn trip(&self) -> Duration {
        self.way.map_or(Duration::from_millis(50), |w| w.0)
    }

    fn speed(&self) -> f64 {
        self.trips.iter().map(|t| t.1).fold(0.0, f64::max)
    }

    fn room(&self) -> usize {
        ((self.speed() * self.trip().as_secs_f64() * 1.25) as usize).clamp(LEAST, MOST)
    }

    /// Somebody used the keyboard or the pointer.
    pub fn touch(&mut self, now: Instant) {
        self.touched = Some(now);
    }

    /// How long a film still has to wait.
    pub fn pause(&self, now: Instant) -> Option<Duration> {
        let left = self.pause?.checked_duration_since(now).filter(|d| !d.is_zero())?;
        self.touched.is_none_or(|t| now.saturating_duration_since(t) > HURRY).then_some(left)
    }

    /// `bytes` of the last picture were of what does not stop moving.
    pub fn film(&mut self, bytes: usize, now: Instant) {
        let (most, pictures) = match self.lively {
            Some(points) if self.trip() < NEAR && self.quality >= 75 => ((LIVELY.0 * points / POINTS).clamp(LIVELY.0, LIVELY_MOST), LIVELY.1),
            _ => (FILM, FILM_PICTURES),
        };
        self.pause = (bytes > 0).then(|| now + Duration::from_secs_f64(bytes as f64 / most as f64).min(SLOWEST));
        let aim = most / pictures;
        if bytes > aim {
            self.moving = self.moving.saturating_sub(if bytes > 2 * aim { 12 } else { 4 }).max(FILM_WORST);
        } else if bytes < aim * 7 / 10 {
            self.moving = (self.moving + 2).min(BEST);
        }
    }

    pub fn open(&self) -> bool {
        self.sent.is_empty() || !self.drain && self.flying < self.room() && self.sent.len() < PICTURES
    }

    pub fn sent(&mut self, number: u32, bytes: usize, now: Instant) {
        let alone = self.sent.is_empty();
        if alone {
            // The time without anything to send says nothing of the network.
            self.arrived.1 = now;
        }
        self.sent.push_back(Sent { number, bytes, at: now, before: self.arrived, alone });
        self.flying += bytes;
    }

    /// The browser has drawn up to this one.
    pub fn drawn(&mut self, number: u32, now: Instant) {
        let Some(k) = self.sent.iter().position(|s| s.number == number) else { return };
        let mut last = None;
        for s in self.sent.drain(..=k) {
            self.flying -= s.bytes;
            self.arrived.0 += s.bytes as u64;
            last = Some(s);
        }
        self.arrived.1 = now;
        let Some(s) = last else { return };
        let (trip, took) = (now - s.at, (now - s.before.1).as_secs_f64().max(0.001));
        self.trips.push_back((trip, (self.arrived.0 - s.before.0) as f64 / took));
        if self.trips.len() > 40 {
            self.trips.pop_front();
        }
        if s.alone || trip < self.trip() {
            (self.way, self.drain) = (Some((trip, now)), false);
        } else if let Some((way, at)) = self.way {
            // It may have changed, and only an empty way tells.
            let least = self.trips.iter().map(|t| t.0).min().unwrap_or(way);
            self.drain = now - at > REMEMBER && least > way * 5 / 4;
        }
        // What it took beyond the way itself is what somebody waits for.
        let late = trip.saturating_sub(self.trip());
        self.quality = if late > Duration::from_millis(90) {
            self.quality.saturating_sub(10).max(WORST)
        } else if late < Duration::from_millis(35) {
            (self.quality + 3).min(BEST)
        } else {
            self.quality
        };
    }

    pub fn want(&self, exact: bool) -> Want {
        // Without anything on its way there is time for detail, in portions that do not hold up
        // what may come.
        let spare = if self.sent.is_empty() { ((self.speed() * 0.05) as usize).clamp(16 << 10, 1 << 20) } else { 0 };
        Want { quality: self.quality, moving: self.moving, exact, spare }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A network with this many bytes per second and this way back and forth, always with something
    /// new to send. Returns pictures per second, the longest age of one when it arrives and the quality.
    fn run(speed: f64, way: f64, size: impl Fn(u8) -> usize) -> (f64, f64, u8) {
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut f = Flow::new(t0);
        let (mut now, mut free, mut number, mut acks, mut worst, mut count) = (0.0, 0.0f64, 0, VecDeque::new(), 0.0f64, 0);
        while now < 20.0 {
            while acks.front().is_some_and(|(t, _)| *t <= now) {
                let (t, n) = acks.pop_front().unwrap();
                f.drawn(n, at(t));
            }
            if f.open() {
                number += 1;
                let bytes = size(f.want(false).quality);
                f.sent(number, bytes, at(now));
                free = free.max(now) + bytes as f64 / speed;
                if now > 5.0 {
                    worst = worst.max(free + way / 2.0 - now);
                    count += 1;
                }
                acks.push_back((free + way, number));
            }
            now += 0.03;
        }
        (count as f64 / 15.0, worst, f.quality)
    }

    #[test]
    fn a_slow_network_gets_newer_pictures_and_not_a_queue() {
        let size = |q: u8| 40_000 * q as usize / 50;
        let (many, late, quality) = run(20e6, 0.02, size);
        assert!(many > 25.0 && late < 0.05 && quality > 80, "{many} {late} {quality}");
        let (many, late, quality) = run(300e3, 0.08, size);
        assert!(many > 5.0 && late < 0.4 && quality < 60, "{many} {late} {quality}");
        let (many, late, _) = run(10e6, 0.16, size);
        assert!(many > 20.0 && late < 0.2, "{many} {late}");
    }

    #[test]
    fn a_film_has_a_limit_and_a_hand_does_not_wait_for_it() {
        let t0 = Instant::now();
        let mut f = Flow::new(t0);
        let (mut now, mut all, mut count) = (t0, 0, 0);
        while now < t0 + Duration::from_secs(10) {
            if f.pause(now).is_none() {
                let bytes = 1000 * f.want(false).moving as usize;
                f.film(bytes, now);
                if now > t0 + Duration::from_secs(2) {
                    (all, count) = (all + bytes, count + 1);
                }
            }
            now += Duration::from_millis(5);
        }
        assert!(all / 8 < FILM * 11 / 10 && count > 12 * 8, "{all} {count}");
        f.film(1 << 20, now);
        assert_eq!(f.pause(now), Some(SLOWEST));
        f.touch(now);
        assert_eq!(f.pause(now), None);
        // What is not a film neither waits nor lowers anything.
        let quality = f.moving;
        f.film(0, now + HURRY * 2);
        assert!(f.pause(now + HURRY * 2).is_none() && f.moving >= quality);
        // An Android has more, when it is near.
        let mut f = Flow::new(t0);
        f.lively = Some(1280 * 720);
        f.film(60_000, t0);
        assert_eq!(f.pause(t0), Some(SLOWEST), "nothing is known of the network yet");
        f.sent(1, 60_000, t0);
        f.drawn(1, t0 + Duration::from_millis(3));
        f.film(60_000, t0);
        assert_eq!(f.pause(t0).unwrap().as_millis(), 30);
        // As many pictures of a larger screen, and never without end.
        f.lively = Some(1920 * 1080);
        f.film(135_000, t0);
        assert_eq!(f.pause(t0).unwrap().as_millis(), 30);
        f.lively = Some(8192 * 8192);
        f.film(135_000, t0);
        assert_eq!(f.pause(t0).unwrap().as_millis(), 30);
    }

    #[test]
    fn a_strange_answer_changes_nothing() {
        let now = Instant::now();
        let mut f = Flow::new(now);
        f.drawn(9, now);
        f.sent(1, 1 << 20, now);
        assert!(!f.open());
        f.drawn(2, now);
        assert!(!f.open());
        f.drawn(1, now);
        assert!(f.open() && f.flying == 0);
    }
}
