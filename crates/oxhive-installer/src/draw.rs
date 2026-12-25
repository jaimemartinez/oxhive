//! What is drawn, in memory: boxes, lines and text with soft edges. Sizes are those of a screen of 1024x768, and `scale`
//! makes them larger.
use fontdue::Font;
use std::collections::BTreeMap;

pub type Color = u32;
pub const BACK: Color = 0xffffff;
pub const CHROME: Color = 0xf3f3f4;
pub const FILL: Color = 0xf1f1f1;
pub const LINE: Color = 0xdededf;
pub const EDGE: Color = 0xc4c4c7;
pub const TEXT: Color = 0x1b1b1d;
pub const MUTED: Color = 0x626267;
pub const FAINT: Color = 0xa9a9ad;
pub const ACCENT: Color = 0x0a62cf;
pub const TINT: Color = 0xe6effb;
pub const OK: Color = 0x23823b;
pub const WARN: Color = 0xa85c00;
pub const BAD: Color = 0xc62a20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn grow(&self, n: f32) -> Rect {
        rect(self.x - n, self.y - n, self.w + 2.0 * n, self.h + 2.0 * n)
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// How a text is written: its size, whether it is strong, and its color.
#[derive(Clone, Copy)]
pub struct Style(pub f32, pub bool, pub Color);

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub scale: f32,
    pub pixels: Vec<Color>,
    #[cfg(test)]
    pub written: Vec<String>,
    fonts: [Font; 2],
    drawn: BTreeMap<(bool, char, u32), (fontdue::Metrics, Vec<u8>)>,
}

impl Canvas {
    /// `None` if the screen is too small for the questions.
    pub fn new(width: usize, height: usize, fonts: [Font; 2]) -> Option<Self> {
        let fits = (width as f32 / 1024.0).min(height as f32 / 768.0);
        // In steps, so that lines stay sharp.
        let scale = (fits * 4.0).floor() / 4.0;
        (scale >= 0.75).then(|| Self { width, height, scale: scale.min(4.0), pixels: vec![BACK; width * height], #[cfg(test)] written: vec![], fonts, drawn: BTreeMap::new() })
    }

    /// The size of the screen in units of drawing.
    pub fn size(&self) -> (f32, f32) {
        (self.width as f32 / self.scale, self.height as f32 / self.scale)
    }

    pub fn clear(&mut self) {
        self.pixels.fill(BACK);
        #[cfg(test)]
        self.written.clear();
    }

    fn blend(&mut self, x: usize, y: usize, color: Color, part: f32) {
        let p = &mut self.pixels[y * self.width + x];
        if part >= 0.998 {
            *p = color;
            return;
        }
        let one = |shift: u32| {
            let (a, b) = ((*p >> shift & 255) as f32, (color >> shift & 255) as f32);
            ((a + (b - a) * part).round() as u32) << shift
        };
        *p = one(16) | one(8) | one(0);
    }

    /// Paints where `far` (in pixels, negative inside) says, only looking around `r`.
    fn shape(&mut self, r: Rect, color: Color, far: impl Fn(f32, f32) -> f32) {
        let s = self.scale;
        let r = rect(r.x * s, r.y * s, r.w * s, r.h * s).grow(1.0);
        let end = |v: f32, most: usize| (v.ceil().max(0.0) as usize).min(most);
        for y in end(r.y.floor(), self.height)..end(r.bottom(), self.height) {
            for x in end(r.x.floor(), self.width)..end(r.x + r.w, self.width) {
                let part = (0.5 - far(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if part > 0.0 {
                    self.blend(x, y, color, part);
                }
            }
        }
    }

    pub fn fill(&mut self, r: Rect, round: f32, color: Color) {
        let far = boxed(r, round, self.scale);
        self.shape(r, color, far);
    }

    /// Only the border, inside `r`.
    pub fn border(&mut self, r: Rect, round: f32, wide: f32, color: Color) {
        let far = boxed(r, round, self.scale);
        let wide = (wide * self.scale).max(1.0);
        self.shape(r, color, move |x, y| {
            let d = far(x, y);
            d.max(-d - wide)
        });
    }

    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), wide: f32, color: Color) {
        let s = self.scale;
        let around = rect(from.0.min(to.0), from.1.min(to.1), (from.0 - to.0).abs(), (from.1 - to.1).abs()).grow(wide);
        let (a, b) = ((from.0 * s, from.1 * s), (to.0 * s, to.1 * s));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = (dx * dx + dy * dy).max(0.0001);
        self.shape(around, color, move |x, y| {
            let t = (((x - a.0) * dx + (y - a.1) * dy) / long).clamp(0.0, 1.0);
            (x - a.0 - t * dx).hypot(y - a.1 - t * dy) - wide * s / 2.0
        });
    }

    fn glyph(&mut self, strong: bool, c: char, size: f32) -> &(fontdue::Metrics, Vec<u8>) {
        let font = &self.fonts[strong as usize];
        self.drawn.entry((strong, c, (size * 16.0) as u32)).or_insert_with(|| font.rasterize(c, size))
    }

    pub fn wide(&self, text: &str, Style(size, strong, _): Style) -> f32 {
        text.chars().map(|c| self.fonts[strong as usize].metrics(c, size * self.scale).advance_width).sum::<f32>() / self.scale
    }

    /// Writes with the middle of its letters at `y`, and says where it ends.
    pub fn text(&mut self, x: f32, y: f32, text: &str, style: Style) -> f32 {
        #[cfg(test)]
        self.written.push(text.into());
        let Style(size, strong, color) = style;
        let px = size * self.scale;
        // The height of a capital letter is about 0.72 of the size.
        let base = (y * self.scale + px * 0.36).round() as i32;
        let mut at = x * self.scale;
        for c in text.chars() {
            let (m, dots) = self.glyph(strong, c, px).clone();
            let (left, top) = (at.round() as i32 + m.xmin, base - m.ymin - m.height as i32);
            for (n, &dot) in dots.iter().enumerate().filter(|(_, dot)| **dot > 0) {
                let (x, y) = (left + (n % m.width) as i32, top + (n / m.width) as i32);
                if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
                    self.blend(x as usize, y as usize, color, dot as f32 / 255.0);
                }
            }
            at += m.advance_width;
        }
        at / self.scale
    }

    /// The text in lines that fit. A word that does not fit is cut in pieces.
    pub fn lines(&self, text: &str, style: Style, most: f32) -> Vec<String> {
        let mut out = vec![];
        for line in text.split('\n') {
            let mut now = String::new();
            for word in line.split(' ') {
                let more = if now.is_empty() { word.to_string() } else { format!("{now} {word}") };
                if self.wide(&more, style) <= most {
                    now = more;
                    continue;
                }
                if !now.is_empty() {
                    out.push(std::mem::take(&mut now));
                }
                for c in word.chars() {
                    now.push(c);
                    if self.wide(&now, style) > most && now.chars().count() > 1 {
                        now.pop();
                        out.push(std::mem::replace(&mut now, c.to_string()));
                    }
                }
            }
            out.push(now);
        }
        out
    }

    /// Writes in as many lines as it needs, the first one with its middle at `y`, and says where the next would go.
    pub fn paragraph(&mut self, x: f32, mut y: f32, most: f32, text: &str, style: Style) -> f32 {
        for l in self.lines(text, style, most) {
            self.text(x, y, &l, style);
            y += style.0 * 1.45;
        }
        y
    }

    /// The text, or its beginning if it does not fit.
    pub fn short(&self, text: &str, style: Style, most: f32) -> String {
        if self.wide(text, style) <= most {
            return text.into();
        }
        let mut t: String = text.into();
        while t.pop().is_some() && self.wide(&format!("{t}…"), style) > most {}
        format!("{}…", t.trim_end())
    }
}

/// How far a point is from a box with round corners, in pixels.
fn boxed(r: Rect, round: f32, s: f32) -> impl Fn(f32, f32) -> f32 + Copy {
    let (hw, hh) = (r.w * s / 2.0, r.h * s / 2.0);
    let (cx, cy, round) = (r.x * s + hw, r.y * s + hh, (round * s).min(hw).min(hh));
    move |x, y| {
        let (dx, dy) = ((x - cx).abs() - hw + round, (y - cy).abs() - hh + round);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - round
    }
}
