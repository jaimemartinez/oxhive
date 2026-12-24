//! What the machine plays, at a quarter of its size (IMA ADPCM): 390 kbit/s while something sounds
//! and nothing in silence. Each piece is understood by itself, so one that is lost is not missed.
//!
//! `7, then for each side: level: i16, step: u8, 4 bits for each sample`, the low ones first.

pub const RATE: u32 = 48_000;
/// Samples of each side in a piece: 20 ms.
pub const PIECE: usize = 960;
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const NEXT: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
/// Silence that is still sent, so that nothing is cut.
const TAIL: u32 = 25;

#[derive(Default)]
pub struct Sound {
    /// Samples that do not fill a piece yet, left and right in turns.
    left: Vec<i16>,
    odd: Vec<u8>,
    step: [i32; 2],
    silent: u32,
}

impl Sound {
    /// From 16 bits, two sides, little endian.
    pub fn add(&mut self, b: &[u8]) -> Vec<Vec<u8>> {
        self.odd.extend(b);
        let whole = self.odd.len() / 2 * 2;
        self.left.extend(self.odd[..whole].as_chunks().0.iter().map(|c| i16::from_le_bytes(*c)));
        self.odd.drain(..whole);
        let all = std::mem::take(&mut self.left);
        let (pieces, rest) = all.as_chunks::<{ 2 * PIECE }>();
        let out = pieces.iter().filter_map(|p| {
            self.silent = if p.iter().all(|s| s.unsigned_abs() < 4) { self.silent.saturating_add(1) } else { 0 };
            (self.silent <= TAIL).then(|| self.piece(p))
        }).collect();
        self.left = rest.to_vec();
        out
    }

    fn piece(&mut self, p: &[i16]) -> Vec<u8> {
        let mut out = vec![7];
        for side in 0..2 {
            let mut level = p[side] as i32;
            let mut i = self.step[side];
            out.extend((level as i16).to_le_bytes());
            out.push(i as u8);
            let mut half = None;
            for s in p.iter().skip(side).step_by(2) {
                let (step, diff) = (STEPS[i as usize], *s as i32 - level);
                let (mut code, mut rest, mut moved) = (0u8, diff.abs(), step >> 3);
                for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
                    if rest >= part {
                        code |= bit;
                        rest -= part;
                        moved += part;
                    }
                }
                if diff < 0 {
                    code |= 8;
                    moved = -moved;
                }
                level = (level + moved).clamp(-32768, 32767);
                i = (i + NEXT[code as usize & 7]).clamp(0, 88);
                match half.take() {
                    None => half = Some(code),
                    Some(low) => out.push(low | code << 4),
                }
            }
            self.step[side] = i;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the page does it.
    fn hear(b: &[u8]) -> Vec<[i16; 2]> {
        assert_eq!((b[0], b.len()), (7, 1 + 2 * (3 + PIECE / 2)));
        let mut out = vec![[0; 2]; PIECE];
        for (side, b) in b[1..].as_chunks::<{ 3 + PIECE / 2 }>().0.iter().enumerate() {
            let (mut level, mut i) = (i16::from_le_bytes([b[0], b[1]]) as i32, b[2] as i32);
            for (n, o) in out.iter_mut().enumerate() {
                let code = b[3 + n / 2] >> (n % 2 * 4) & 15;
                let step = STEPS[i as usize];
                let moved = (step >> 3) + [4, 2, 1].iter().zip([step, step >> 1, step >> 2]).filter(|(b, _)| code & **b != 0).map(|(_, p)| p).sum::<i32>();
                level = (level + if code & 8 != 0 { -moved } else { moved }).clamp(-32768, 32767);
                i = (i + NEXT[code as usize & 7]).clamp(0, 88);
                o[side] = level as i16;
            }
        }
        out
    }

    #[test]
    fn sounds_like_what_was_played() {
        let wave = |n: usize, hz: f64| ((n as f64 * hz * std::f64::consts::TAU / RATE as f64).sin() * 12_000.) as i16;
        let samples: Vec<[i16; 2]> = (0..RATE as usize).map(|n| [wave(n, 440.), wave(n, 1500.)]).collect();
        let bytes: Vec<u8> = samples.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
        let mut s = Sound::default();
        // In pieces that fit nothing.
        let sent: Vec<_> = bytes.chunks(777).flat_map(|c| s.add(c)).collect();
        assert_eq!(sent.len(), 50);
        assert!(sent.iter().map(Vec::len).sum::<usize>() < bytes.len() / 3);
        let heard: Vec<_> = sent.iter().flat_map(|p| hear(p)).collect();
        for side in 0..2 {
            let (mut signal, mut noise) = (0., 0.);
            for (a, b) in samples.iter().zip(&heard).skip(PIECE) {
                signal += (a[side] as f64).powi(2);
                noise += (a[side] as f64 - b[side] as f64).powi(2);
            }
            assert!(10. * (signal / noise).log10() > 25., "side {side}: {:.1} dB", 10. * (signal / noise).log10());
        }
    }

    #[test]
    fn silence_costs_nothing() {
        let mut s = Sound::default();
        assert_eq!(s.add(&vec![0; RATE as usize * 4]).len(), TAIL as usize);
        assert!(s.add(&vec![0; RATE as usize * 4]).is_empty());
        assert_eq!(s.add(&[100; PIECE * 4]).len(), 1, "and it comes back at once");
    }
}
