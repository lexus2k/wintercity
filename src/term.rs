//! Terminal output. Every character cell covers two rendered pixels (top and
//! bottom). The `Charset` decides how a cell is drawn: as a half block with
//! two colours, or as a character whose density shows the brightness
//! (shade blocks, ASCII art, or plain ASCII without colour). Only cells that
//! changed since the previous frame are re-sent.

use std::io::{self, Write};

/// How pixels are turned into characters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Charset {
    /// `▀` with foreground = top pixel and background = bottom pixel.
    Blocks,
    /// `░▒▓█` in colour on black; `▀`/`▄` keep sharp horizontal edges.
    Shade,
    /// Coloured ASCII art: ` .:-=+*#%@`, with top/bottom-heavy characters at edges.
    Ascii,
    /// The ASCII characters without any colour codes.
    Mono,
}

impl Charset {
    pub const ALL: [Charset; 4] = [Charset::Blocks, Charset::Shade, Charset::Ascii, Charset::Mono];

    pub fn name(self) -> &'static str {
        match self {
            Charset::Blocks => "blocks",
            Charset::Shade => "shade",
            Charset::Ascii => "ascii",
            Charset::Mono => "mono",
        }
    }

    pub fn parse(s: &str) -> Option<Charset> {
        Charset::ALL.into_iter().find(|c| c.name() == s)
    }

    pub fn next(self) -> Charset {
        let i = Charset::ALL.iter().position(|&c| c == self).unwrap_or(0);
        Charset::ALL[(i + 1) % Charset::ALL.len()]
    }
}

/// One character cell: the character and its colours (`None` = terminal default).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Glyph {
    pub ch: char,
    pub fg: Option<[u8; 3]>,
    pub bg: Option<[u8; 3]>,
}

/// What kind of surface a pixel shows, so the ASCII modes can draw snow as
/// snow and grass as grass instead of only by brightness. A pixel's `tex`
/// byte is `class | variant << 4`; the variant (0..15) comes from a hash of
/// the world position so the pattern stays put when the camera moves.
pub mod surf {
    pub const PLAIN: u16 = 0;
    pub const SNOW: u16 = 1;
    pub const GRASS: u16 = 2;
    pub const LEAVES: u16 = 3;
    pub const FIELD: u16 = 4;
    pub const WATER: u16 = 5;
    pub const ICE: u16 = 6;
    pub const ROAD: u16 = 7;
    pub const FOLIAGE: u16 = 8;
    pub const FLOWERS: u16 = 9;
    /// Sidewalks and plazas.
    pub const PAVE: u16 = 10;
    /// Empty sky (drawn blank so it doesn't compete with the scene).
    pub const SKY: u16 = 11;
    /// Falling particles: drawn over anything else in the cell.
    pub const FLAKE: u16 = 12;
    pub const RAIN: u16 = 13;
    pub const LEAF: u16 = 14;
    /// Sun, moon and stars.
    pub const STAR: u16 = 15;
    /// Road markings and zebra crossings.
    pub const MARK: u16 = 16;
    /// Tyre tracks and footprints in snow.
    pub const TRACK: u16 = 17;
    pub const SAND: u16 = 18;
    pub const CLASS: u16 = 31;

    /// Flags above the class and variant bits.
    /// An object outline or crease, found from the geometry.
    pub const EDGE: u16 = 1 << 9;
    /// Part of a car or a person.
    pub const ENTITY: u16 = 1 << 10;
    /// Part of the player (or the player's car).
    pub const PLAYER: u16 = 1 << 11;
    /// On a road tile (used to outline the kerbs).
    pub const ROADWAY: u16 = 1 << 12;

    pub fn tex(class: u16, variant: u32) -> u16 {
        class | ((variant & 15) as u16) << 5
    }

    pub fn variant(t: u16) -> u16 {
        (t >> 5) & 15
    }
}

/// Characters for each surface class, picked by the position variant.
/// Large surfaces are sparse on purpose: the ground should be a calm
/// texture, so that buildings, cars and people stand out.
pub fn surface_glyph(class: u16, variant: u16) -> Option<char> {
    let set: &[u8; 16] = match class {
        surf::SNOW => b". ' .  ` . '  . ",
        surf::GRASS => b", ' \" ,  ' , \"  ",
        surf::LEAVES => b", . *  ,  ' , o ",
        surf::FIELD => b"i l | i  l i | l",
        surf::WATER => b"~ ~~ ~  ~~ ~ ~ ~",
        surf::ICE => b"- _  -  _ -  - _",
        surf::ROAD => b"                ",
        surf::PAVE => b"+ .  . + .  . . ",
        surf::FOLIAGE => b"%&@%8&%@&%Q%&@%8",
        surf::FLOWERS => b"*o@*,*o'*@,*o*'*",
        surf::SKY => b"                ",
        surf::STAR => b"****************",
        surf::SAND => b". :  .  : .   . ",
        surf::TRACK => b"::::;:::::;:::::",
        surf::MARK => b"================",
        surf::FLAKE => b"*********+*****+",
        surf::RAIN => b"//|/////|//////|",
        surf::LEAF => b",*~',*,~*',,*~',",
        _ => return None,
    };
    Some(set[variant as usize & 15] as char)
}

/// The 16 characters the 3D window's ASCII look uses for a surface class. For
/// plain surfaces and moving things they go from dark to bright.
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub fn glyph_set(class: u16) -> [char; 16] {
    std::array::from_fn(|k| match class {
        surf::PLAIN => pick(&ASCII_RAMP, k as f32 / 15.0),
        20 => pick(&ENTITY_RAMP, k as f32 / 15.0),
        21 => '@',
        c => surface_glyph(c, k as u16).unwrap_or(' '),
    })
}

fn is_particle(t: u16) -> bool {
    matches!(t & surf::CLASS, surf::FLAKE | surf::RAIN | surf::LEAF)
}

/// Characters for cars and people: always solid, so they stand out.
const ENTITY_RAMP: [char; 5] = ['o', '+', '#', '%', '@'];

/// How much of its colour a cell keeps as background in the `ascii` mode.
const BG_LEVEL: f32 = 0.55;

/// Colours of a cell in the `ascii` mode: the scene's colour, dimmed, as
/// background, and a brighter tint of it for the character.
fn ascii_colours(src: [u8; 3]) -> ([u8; 3], [u8; 3]) {
    let bg = src.map(|x| (x as f32 * BG_LEVEL) as u8);
    let i = ink(src);
    let fg = [0, 1, 2].map(|k| ((i[k] as u16 * 3 + src[k] as u16) / 4) as u8);
    (fg, bg)
}

fn styled(colour: bool, ch: char, src: [u8; 3]) -> Glyph {
    if !colour {
        return Glyph { ch, fg: None, bg: None };
    }
    let (fg, bg) = ascii_colours(src);
    Glyph {
        ch,
        fg: (ch != ' ').then_some(fg),
        bg: Some(bg),
    }
}

/// `tex` holds a surface value per pixel (see `surf`), or is empty.
pub fn frame_glyphs(
    cs: Charset,
    px: &[[u8; 3]],
    tex: &[u16],
    pw: usize,
    rows: usize,
    levels: &mut Levels,
    out: &mut Vec<Glyph>,
) {
    out.clear();
    match cs {
        Charset::Blocks | Charset::Shade => {
            for r in 0..rows {
                for c in 0..pw {
                    out.push(block_glyph(cs, px[2 * r * pw + c], px[(2 * r + 1) * pw + c]));
                }
            }
        }
        Charset::Ascii | Charset::Mono => ascii_frame(cs == Charset::Ascii, px, tex, pw, rows, levels, out),
    }
}

/// ASCII art from the frame. Per cell, in order of priority: falling
/// particles; the player (`@`); cars and people (solid characters);
/// outlines found by the renderer, drawn as connected lines `_ - | / \`;
/// surface textures (sparse); and a brightness ramp for everything else.
fn ascii_frame(
    colour: bool,
    px: &[[u8; 3]],
    tex: &[u16],
    pw: usize,
    rows: usize,
    levels: &mut Levels,
    out: &mut Vec<Glyph>,
) {
    let n = pw * rows;
    if n == 0 {
        return;
    }
    let has_tex = tex.len() >= 2 * n;
    let top_i = |i: usize| 2 * (i / pw) * pw + i % pw;
    let bot_i = |i: usize| (2 * (i / pw) + 1) * pw + i % pw;
    let tx = |pi: usize| if has_tex { tex[pi] } else { 0 };

    // Auto-levels: stretch the 3rd..97th percentile of cell brightness.
    let m_raw: Vec<f32> = (0..n)
        .map(|i| (luma(px[top_i(i)]) + luma(px[bot_i(i)])) * 0.5)
        .collect();
    let mut hist = [0u32; 64];
    for &v in &m_raw {
        hist[(v * 63.0) as usize] += 1;
    }
    let pct = |p: f32| {
        let target = (p * n as f32) as u32;
        let mut acc = 0;
        for (k, h) in hist.iter().enumerate() {
            acc += h;
            if acc > target {
                return k as f32 / 63.0;
            }
        }
        1.0
    };
    let (mut lo, mut hi) = (pct(0.03), pct(0.97) + 1.0 / 63.0);
    if hi - lo < MIN_RANGE {
        // A nearly flat frame keeps its absolute brightness: white stays dense.
        lo = ((lo + hi) * 0.5 - MIN_RANGE * 0.5).clamp(0.0, 1.0 - MIN_RANGE);
        hi = lo + MIN_RANGE;
    }
    levels.adapt(lo, hi);
    let range = (levels.hi - levels.lo).max(1e-3);
    let m: Vec<f32> = m_raw
        .iter()
        .map(|&x| ((x - levels.lo) / range).clamp(0.0, 1.0))
        .collect();

    // Cells that are part of an outline (but not of a car or person, which
    // are drawn solid).
    let line: Vec<bool> = (0..n)
        .map(|i| {
            let t = tx(top_i(i)) | tx(bot_i(i));
            t & surf::EDGE != 0 && t & surf::ENTITY == 0
        })
        .collect();
    let at = |r: isize, c: isize| {
        r >= 0 && c >= 0 && r < rows as isize && c < pw as isize && line[r as usize * pw + c as usize]
    };

    for i in 0..n {
        let (top, bot) = (px[top_i(i)], px[bot_i(i)]);
        let (tt, tb) = (tx(top_i(i)), tx(bot_i(i)));
        let avg = average(top, bot);
        // Falling snow, rain and leaves are drawn over everything.
        if let Some((t, src)) = [(tt, top), (tb, bot)].into_iter().find(|(t, _)| is_particle(*t)) {
            out.push(styled(
                colour,
                surface_glyph(t & surf::CLASS, surf::variant(t)).unwrap_or('*'),
                src,
            ));
            continue;
        }
        if (tt | tb) & surf::PLAYER != 0 {
            out.push(styled(colour, '@', avg));
            continue;
        }
        if (tt | tb) & surf::ENTITY != 0 {
            out.push(styled(colour, pick(&ENTITY_RAMP, m[i]), avg));
            continue;
        }
        if line[i] {
            let (r, c) = ((i / pw) as isize, (i % pw) as isize);
            let (n_, s_, w_, e_) = (at(r - 1, c), at(r + 1, c), at(r, c - 1), at(r, c + 1));
            let (ne, nw, se, sw) = (at(r - 1, c + 1), at(r - 1, c - 1), at(r + 1, c + 1), at(r + 1, c - 1));
            let flat = if tt & surf::EDGE == 0 { '_' } else { '-' };
            let ch = if w_ && e_ && !n_ && !s_ {
                Some(flat)
            } else if n_ && s_ {
                Some('|')
            } else if (ne || sw) && !(nw || se) {
                Some('/')
            } else if (nw || se) && !(ne || sw) {
                Some('\\')
            } else if n_ || s_ {
                Some('|')
            } else if w_ || e_ {
                Some(flat)
            } else {
                None // a lone edge pixel: not worth a line
            };
            if let Some(ch) = ch {
                out.push(styled(colour, ch, avg));
                continue;
            }
        }
        // The top pixel's surface, unless only the bottom one has one.
        let t = if tt & surf::CLASS != 0 { tt } else { tb };
        let ch = match surface_glyph(t & surf::CLASS, surf::variant(t)) {
            Some(_) if m[i] < 0.05 && t & surf::CLASS != surf::STAR => ' ',
            Some(ch) => ch,
            None => pick(&ASCII_RAMP, m[i]),
        };
        out.push(styled(colour, ch, avg));
    }
}

/// Roughly increasing ink coverage.
const ASCII_RAMP: [char; 10] = [' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];

const SHADE_RAMP: [char; 5] = [' ', '░', '▒', '▓', '█'];

/// Brightness difference between the two pixels of a cell that counts as an edge.
const EDGE: f32 = 0.3;

/// Narrowest brightness window auto-levels may stretch to the full ramp.
const MIN_RANGE: f32 = 0.25;

const BLACK: [u8; 3] = [0, 0, 0];

/// HSV value: the brightest channel, 0..1.
fn value(c: [u8; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) as f32 / 255.0
}

fn luma(c: [u8; 3]) -> f32 {
    (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0
}

fn average(a: [u8; 3], b: [u8; 3]) -> [u8; 3] {
    [0, 1, 2].map(|k| ((a[k] as u16 + b[k] as u16) / 2) as u8)
}

/// The colour at full strength; the character's density supplies the
/// brightness, so ink x density roughly reproduces the original colour.
fn ink(c: [u8; 3]) -> [u8; 3] {
    let v = value(c).max(0.05);
    c.map(|x| ((x as f32 / v).min(255.0)) as u8)
}

fn pick(ramp: &[char], t: f32) -> char {
    let n = ramp.len();
    let i = (t.clamp(0.0, 1.0) * (n - 1) as f32 + 0.5) as usize;
    ramp[i.min(n - 1)]
}

/// Glyph for the modes that need no neighbours: half blocks and shade blocks.
fn block_glyph(cs: Charset, top: [u8; 3], bot: [u8; 3]) -> Glyph {
    if cs == Charset::Blocks {
        return if top == bot {
            Glyph {
                ch: ' ',
                fg: None,
                bg: Some(bot),
            }
        } else {
            Glyph {
                ch: '▀',
                fg: Some(top),
                bg: Some(bot),
            }
        };
    }
    // Shade: HSV value drives the density so that ink x coverage matches.
    let (vt, vb) = (value(top), value(bot));
    let (ch, fg) = if vt - vb > EDGE {
        ('▀', top)
    } else if vb - vt > EDGE {
        ('▄', bot)
    } else {
        let avg = average(top, bot);
        (pick(&SHADE_RAMP, (vt + vb) * 0.5), ink(avg))
    };
    if ch == ' ' {
        Glyph {
            ch,
            fg: None,
            bg: Some(BLACK),
        }
    } else {
        Glyph {
            ch,
            fg: Some(fg),
            bg: Some(BLACK),
        }
    }
}

/// Brightness window that ASCII modes stretch to the full character ramp.
/// It follows the scene gradually so the picture doesn't flicker.
#[derive(Clone, Copy, Debug)]
pub struct Levels {
    lo: f32,
    hi: f32,
    fresh: bool,
}

impl Default for Levels {
    fn default() -> Levels {
        Levels {
            lo: 0.0,
            hi: 1.0,
            fresh: true,
        }
    }
}

impl Levels {
    fn adapt(&mut self, lo: f32, hi: f32) {
        if self.fresh {
            (self.lo, self.hi, self.fresh) = (lo, hi, false);
        } else {
            self.lo += (lo - self.lo) * 0.12;
            self.hi += (hi - self.hi) * 0.12;
        }
    }
}

pub fn dump_cells(cs: Charset, px: &[[u8; 3]], tex: &[u16], pw: usize, ph: usize) -> String {
    let hex = |c: Option<[u8; 3]>| c.map_or("-".to_string(), |c| format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2]));
    let rows = ph / 2;
    let mut glyphs = Vec::new();
    frame_glyphs(cs, px, tex, pw, rows, &mut Levels::default(), &mut glyphs);
    let mut s = format!("{pw} {rows}\n");
    for g in glyphs {
        s.push_str(&format!("{:x} {} {}\n", g.ch as u32, hex(g.fg), hex(g.bg)));
    }
    s
}

/// Characters drawn on top of the picture (menus). `None` lets the picture through.
pub struct TextLayer {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Option<Glyph>>,
}

impl TextLayer {
    pub fn new(cols: usize, rows: usize) -> TextLayer {
        TextLayer {
            cols,
            rows,
            cells: vec![None; cols * rows],
        }
    }

    pub fn put(&mut self, x: usize, y: usize, g: Glyph) {
        if x < self.cols && y < self.rows {
            self.cells[y * self.cols + x] = Some(g);
        }
    }

    /// Write text starting at (x, y); returns the column after it.
    pub fn text(&mut self, x: usize, y: usize, s: &str, fg: [u8; 3], bg: [u8; 3]) -> usize {
        let mut cx = x;
        for ch in s.chars() {
            self.put(
                cx,
                y,
                Glyph {
                    ch,
                    fg: Some(fg),
                    bg: Some(bg),
                },
            );
            cx += 1;
        }
        cx
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    TrueColor,
    Ansi256,
}

pub struct Term {
    pub cols: usize,
    pub rows: usize,
    mode: ColorMode,
    charset: Charset,
    levels: Levels,
    qpx: Vec<[u8; 3]>,
    glyphs: Vec<Glyph>,
    prev: Vec<u128>,
    prev_status: String,
    force: bool,
    buf: Vec<u8>,
}

impl Term {
    pub fn new(cols: usize, rows: usize, mode: ColorMode, charset: Charset) -> Term {
        let mut t = Term {
            cols: 0,
            rows: 0,
            mode,
            charset,
            levels: Levels::default(),
            qpx: Vec::new(),
            glyphs: Vec::new(),
            prev: Vec::new(),
            prev_status: String::new(),
            force: true,
            buf: Vec::new(),
        };
        t.resize(cols, rows);
        t
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.prev = vec![u128::MAX; cols * rows];
        self.force = true;
    }

    pub fn charset(&self) -> Charset {
        self.charset
    }

    pub fn color_mode(&self) -> ColorMode {
        self.mode
    }

    pub fn set_color_mode(&mut self, mode: ColorMode) {
        self.mode = mode;
        self.force = true;
    }

    pub fn set_charset(&mut self, cs: Charset) {
        self.charset = cs;
        self.levels = Levels::default();
        self.force = true;
    }

    /// Pixel size of the drawing area (the last row is the status bar).
    pub fn pixel_size(&self) -> (usize, usize) {
        (self.cols, self.rows.saturating_sub(1) * 2)
    }

    fn code(&self, c: [u8; 3]) -> u32 {
        match self.mode {
            // Dropping the two lowest bits makes neighbouring cells share
            // colours more often, which shortens the output a lot.
            ColorMode::TrueColor => ((c[0] & 0xFC) as u32) << 16 | ((c[1] & 0xFC) as u32) << 8 | (c[2] & 0xFC) as u32,
            ColorMode::Ansi256 => ansi256(c) as u32,
        }
    }

    fn put_color(buf: &mut Vec<u8>, mode: ColorMode, fg: bool, code: u32) {
        let layer = if fg { 38 } else { 48 };
        let _ = match mode {
            ColorMode::TrueColor => write!(
                buf,
                "\x1b[{layer};2;{};{};{}m",
                code >> 16,
                (code >> 8) & 0xFF,
                code & 0xFF
            ),
            ColorMode::Ansi256 => write!(buf, "\x1b[{layer};5;{code}m"),
        };
    }

    /// Build the escape sequence for a frame. Split from `present` for tests.
    pub fn encode(
        &mut self,
        px: &[[u8; 3]],
        tex: &[u16],
        pw: usize,
        status: &str,
        overlay: Option<&TextLayer>,
    ) -> &[u8] {
        self.buf.clear();
        let mode = self.mode;
        let draw_rows = self.rows.saturating_sub(1);
        const NONE: u32 = u32::MAX;
        let mut cur_fg = NONE;
        let mut cur_bg = NONE;
        let mut cursor: Option<(usize, usize)> = None;
        if self.force {
            self.buf.extend_from_slice(b"\x1b[0m\x1b[2J");
        }
        // The status line ends with a reset, so every frame starts from the
        // terminal's default colours.
        self.buf.extend_from_slice(b"\x1b[0m");
        // Quantise first so tiny colour changes don't cause redraws.
        self.qpx.clear();
        self.qpx.extend(px.iter().map(|p| match mode {
            ColorMode::TrueColor => p.map(|x| x & 0xFC),
            ColorMode::Ansi256 => *p,
        }));
        let rows = draw_rows.min(px.len() / (2 * pw.max(1)));
        frame_glyphs(
            self.charset,
            &self.qpx,
            tex,
            pw,
            rows,
            &mut self.levels,
            &mut self.glyphs,
        );
        let mut utf8 = [0u8; 4];
        for r in 0..rows {
            for c in 0..self.cols.min(pw) {
                let mut g = self.glyphs[r * pw + c];
                if let Some(o) = overlay.filter(|o| c < o.cols && r < o.rows) {
                    if let Some(og) = o.cells[r * o.cols + c] {
                        g = og;
                        if self.charset == Charset::Mono {
                            (g.fg, g.bg) = (None, None);
                        }
                    }
                }
                let fg = g.fg.map_or(NONE, |p| self.code(p));
                let bg = g.bg.map_or(NONE, |p| self.code(p));
                let key = (g.ch as u128) << 64 | (fg as u128) << 32 | bg as u128;
                let k = r * self.cols + c;
                if !self.force && self.prev[k] == key {
                    continue;
                }
                self.prev[k] = key;
                if cursor != Some((r, c)) {
                    let _ = write!(self.buf, "\x1b[{};{}H", r + 1, c + 1);
                }
                if fg != NONE && cur_fg != fg {
                    Self::put_color(&mut self.buf, mode, true, fg);
                    cur_fg = fg;
                }
                if bg != NONE && cur_bg != bg {
                    Self::put_color(&mut self.buf, mode, false, bg);
                    cur_bg = bg;
                }
                self.buf.extend_from_slice(g.ch.encode_utf8(&mut utf8).as_bytes());
                cursor = Some((r, c + 1));
            }
        }
        if self.force || status != self.prev_status {
            // Leave the very last cell empty so no terminal scrolls.
            let width = self.cols.saturating_sub(1);
            let mut line: String = status.chars().take(width).collect();
            let len = line.chars().count();
            line.extend(std::iter::repeat_n(' ', width - len));
            let _ = write!(
                self.buf,
                "\x1b[{};1H\x1b[0m\x1b[38;5;255;48;5;236m{line}\x1b[0m",
                self.rows
            );
            self.prev_status = status.to_string();
        }
        self.force = false;
        &self.buf
    }

    pub fn present(
        &mut self,
        px: &[[u8; 3]],
        tex: &[u16],
        pw: usize,
        status: &str,
        overlay: Option<&TextLayer>,
    ) -> io::Result<()> {
        let bytes = self.encode(px, tex, pw, status, overlay);
        let mut out = io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    }
}

/// Nearest colour in the xterm 256-colour palette (6x6x6 cube or grey ramp).
pub fn ansi256(c: [u8; 3]) -> u8 {
    let to6 = |v: u8| -> u8 {
        if v < 48 {
            0
        } else if v < 115 {
            1
        } else {
            ((v as u16 - 35) / 40) as u8
        }
    };
    let (r, g, b) = (to6(c[0]), to6(c[1]), to6(c[2]));
    let level = |i: u8| if i == 0 { 0 } else { 55 + 40 * i as i32 };
    let cube_err = (level(r) - c[0] as i32).pow(2) + (level(g) - c[1] as i32).pow(2) + (level(b) - c[2] as i32).pow(2);
    let avg = (c[0] as i32 + c[1] as i32 + c[2] as i32) / 3;
    let gi = clamp_i((avg - 3) / 10, 0, 23);
    let gv = 8 + 10 * gi;
    let grey_err = (0..3).map(|k| (gv - c[k] as i32).pow(2)).sum::<i32>();
    if grey_err < cube_err {
        232 + gi as u8
    } else {
        16 + 36 * r + 6 * g + b
    }
}

fn clamp_i(v: i32, lo: i32, hi: i32) -> i32 {
    v.max(lo).min(hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_frames_send_almost_nothing() {
        let mut t = Term::new(10, 4, ColorMode::TrueColor, Charset::Blocks);
        let (pw, ph) = t.pixel_size();
        let px = vec![[100, 150, 200]; pw * ph];
        let first = t.encode(&px, &[], pw, "hi", None).len();
        let second = t.encode(&px, &[], pw, "hi", None).len();
        assert!(first > 50);
        assert_eq!(second, b"\x1b[0m".len(), "only the colour reset");
    }

    #[test]
    fn changed_cell_is_redrawn_with_half_block() {
        let mut t = Term::new(4, 3, ColorMode::TrueColor, Charset::Blocks);
        let (pw, ph) = t.pixel_size();
        let mut px = vec![[0, 0, 0]; pw * ph];
        t.encode(&px, &[], pw, "", None);
        px[0] = [255, 0, 0];
        let out = String::from_utf8(t.encode(&px, &[], pw, "", None).to_vec()).unwrap();
        assert!(out.contains("\x1b[1;1H"));
        assert!(out.contains("38;2;252;0;0"));
        assert!(out.contains('▀'));
    }

    /// Glyphs for a picture given as a function of pixel (x, y).
    fn frame(cs: Charset, w: usize, rows: usize, f: impl Fn(usize, usize) -> u8) -> Vec<Glyph> {
        let px: Vec<[u8; 3]> = (0..w * rows * 2).map(|i| [f(i % w, i / w); 3]).collect();
        let mut out = Vec::new();
        frame_glyphs(cs, &px, &[], w, rows, &mut Levels::default(), &mut out);
        out
    }

    #[test]
    fn surfaces_get_their_own_characters() {
        let (w, rows) = (16, 4);
        let px: Vec<[u8; 3]> = (0..w * rows * 2).map(|i| [200, 200, 205 + (i % 3) as u8]).collect();
        let draw = |class: u16| {
            let tex: Vec<u16> = (0..px.len()).map(|i| surf::tex(class, i as u32 * 7)).collect();
            let mut out = Vec::new();
            frame_glyphs(Charset::Ascii, &px, &tex, w, rows, &mut Levels::default(), &mut out);
            out.iter().map(|g| g.ch).collect::<String>()
        };
        let snow = draw(surf::SNOW);
        assert!(snow.chars().all(|c| ".'` ".contains(c)), "snow: {snow}");
        // Ground textures are sparse, so objects stand out against them.
        assert!(
            snow.chars().filter(|&c| c == ' ').count() * 3 > snow.len(),
            "snow: {snow}"
        );
        let water = draw(surf::WATER);
        assert!(
            water.chars().filter(|&c| c == '~').count() > water.len() / 2,
            "water: {water}"
        );
        // Without surface bytes, the same bright frame is drawn by brightness.
        let mut out = Vec::new();
        frame_glyphs(Charset::Ascii, &px, &[], w, rows, &mut Levels::default(), &mut out);
        assert!(!out.iter().all(|g| ".'` ".contains(g.ch)), "plain frame uses the ramp");
        // A snowflake in either pixel of a cell wins.
        let mut tex = vec![surf::tex(surf::GRASS, 0); px.len()];
        tex[w + 3] = surf::tex(surf::FLAKE, 0);
        let mut out = Vec::new();
        frame_glyphs(Charset::Ascii, &px, &tex, w, rows, &mut Levels::default(), &mut out);
        assert_eq!(out[3].ch, '*');
    }

    #[test]
    fn density_follows_brightness() {
        for cs in [Charset::Shade, Charset::Ascii, Charset::Mono] {
            let ramp: &[char] = if cs == Charset::Shade { &SHADE_RAMP } else { &ASCII_RAMP };
            // A gentle left-to-right gradient: no outlines, only the ramp.
            let g = frame(cs, 64, 3, |x, _| (x * 255 / 63) as u8);
            let row: Vec<usize> = g[64..128]
                .iter()
                .map(|g| ramp.iter().position(|&r| r == g.ch).unwrap())
                .collect();
            assert!(
                row.windows(2).all(|w| w[0] <= w[1]),
                "{cs:?}: brighter must not be sparser: {row:?}"
            );
            assert_eq!(row[0], 0, "{cs:?}: black is empty");
            assert_eq!(*row.last().unwrap(), ramp.len() - 1, "{cs:?}: white is the densest");
        }
    }

    #[test]
    fn flat_frames_keep_absolute_brightness() {
        let white = frame(Charset::Mono, 8, 4, |_, _| 255);
        assert!(white.iter().all(|g| g.ch == '@'));
        let black = frame(Charset::Mono, 8, 4, |_, _| 0);
        assert!(black.iter().all(|g| g.ch == ' '));
    }

    /// Glyphs for a flat grey frame whose surface values come from `f(x, y)`.
    fn with_tex(w: usize, rows: usize, f: impl Fn(usize, usize) -> u16) -> Vec<char> {
        let px = vec![[120, 120, 120]; w * rows * 2];
        let tex: Vec<u16> = (0..px.len()).map(|i| f(i % w, i / w)).collect();
        let mut out = Vec::new();
        frame_glyphs(Charset::Mono, &px, &tex, w, rows, &mut Levels::default(), &mut out);
        out.iter().map(|g| g.ch).collect()
    }

    #[test]
    fn outlines_come_from_the_geometry_as_connected_lines() {
        let edge = surf::tex(surf::SNOW, 1) | surf::EDGE;
        let snow = surf::tex(surf::SNOW, 1);
        // A vertical outline (pixel column 5).
        let g = with_tex(12, 5, |x, _| if x == 5 { edge } else { snow });
        for r in 0..5 {
            assert_eq!(g[r * 12 + 5], '|', "row {r}");
        }
        // A diagonal from top-left to bottom-right: one cell per row.
        let g = with_tex(12, 6, |x, y| if x == y / 2 + 2 { edge } else { snow });
        assert!(g.iter().filter(|&&c| c == '\\').count() >= 4, "{g:?}");
        assert!(!g.contains(&'/'));
        // A horizontal outline in the bottom pixels of a row: `_`.
        let g = with_tex(12, 4, |_, y| if y == 3 { edge } else { snow });
        assert!(g[12..24].iter().all(|&c| c == '_'), "{:?}", &g[12..24]);
        // Brightness steps without a geometric edge draw no line.
        let px: Vec<[u8; 3]> = (0..12 * 8)
            .map(|i| if i % 12 >= 6 { [230; 3] } else { [20; 3] })
            .collect();
        let mut out = Vec::new();
        frame_glyphs(
            Charset::Mono,
            &px,
            &vec![snow; px.len()],
            12,
            4,
            &mut Levels::default(),
            &mut out,
        );
        assert!(!out.iter().any(|g| "|/\\_".contains(g.ch)));
    }

    #[test]
    fn people_and_cars_are_solid_and_the_player_is_an_at_sign() {
        let snow = surf::tex(surf::SNOW, 0);
        let g = with_tex(10, 3, |x, _| match x {
            2 | 3 => surf::ENTITY | surf::EDGE,
            6 => surf::ENTITY | surf::PLAYER,
            _ => snow,
        });
        assert!(
            ENTITY_RAMP.contains(&g[10 + 2]) && ENTITY_RAMP.contains(&g[10 + 3]),
            "{g:?}"
        );
        assert_eq!(g[10 + 6], '@');
    }

    #[test]
    fn shade_edges_use_half_blocks() {
        let (w, k) = ([255, 255, 255], [0, 0, 0]);
        assert_eq!(block_glyph(Charset::Shade, w, k).ch, '▀');
        assert_eq!(block_glyph(Charset::Shade, k, w).ch, '▄');
    }

    #[test]
    fn colour_modes_keep_the_hue_and_mono_has_none() {
        let red = |cs| {
            let px = vec![[100, 20, 20]; 8 * 4];
            let mut out = Vec::new();
            frame_glyphs(cs, &px, &[], 8, 2, &mut Levels::default(), &mut out);
            out[0]
        };
        let g = red(Charset::Ascii);
        let fg = g.fg.unwrap();
        assert!(fg[0] > 200 && fg[1] < 80 && fg[2] < 80, "bright red ink: {fg:?}");
        // The scene's colour, dimmed, fills the cell behind the character.
        assert_eq!(g.bg, Some([55, 11, 11]));
        let m = red(Charset::Mono);
        assert_eq!((m.fg, m.bg), (None, None));
    }

    #[test]
    fn mono_output_has_no_colour_codes() {
        let mut t = Term::new(8, 4, ColorMode::TrueColor, Charset::Mono);
        let (pw, ph) = t.pixel_size();
        let px: Vec<[u8; 3]> = (0..pw * ph).map(|i| [(i * 7 % 256) as u8; 3]).collect();
        let out = String::from_utf8(t.encode(&px, &[], pw, "", None).to_vec()).unwrap();
        let picture = out.split("\x1b[4;1H").next().unwrap(); // before the status line
        assert!(!picture.contains("38;") && !picture.contains("48;"));
        assert!(picture.chars().any(|c| ASCII_RAMP.contains(&c) && c != ' '));
    }

    #[test]
    fn switching_charset_redraws_everything() {
        let mut t = Term::new(6, 3, ColorMode::TrueColor, Charset::Blocks);
        let (pw, ph) = t.pixel_size();
        let px = vec![[200, 200, 200]; pw * ph];
        t.encode(&px, &[], pw, "", None);
        assert!(t.encode(&px, &[], pw, "", None).len() < 10);
        t.set_charset(Charset::Ascii);
        let out = String::from_utf8(t.encode(&px, &[], pw, "", None).to_vec()).unwrap();
        let drawn: Vec<char> = out.chars().filter(|c| ASCII_RAMP[1..].contains(c)).collect();
        assert!(drawn.len() >= 6 * 2, "every cell redrawn as ASCII: {out:?}");
    }

    #[test]
    fn overlay_replaces_cells() {
        let mut t = Term::new(10, 4, ColorMode::TrueColor, Charset::Blocks);
        let (pw, ph) = t.pixel_size();
        let px = vec![[10, 10, 10]; pw * ph];
        let mut layer = TextLayer::new(10, 3);
        layer.text(2, 1, "Hi", [255, 255, 255], [0, 0, 80]);
        let out = String::from_utf8(t.encode(&px, &[], pw, "", Some(&layer)).to_vec()).unwrap();
        assert!(out.contains("Hi"));
        assert!(out.contains("48;2;0;0;80"));
    }

    #[test]
    fn charset_names_round_trip() {
        for cs in Charset::ALL {
            assert_eq!(Charset::parse(cs.name()), Some(cs));
        }
        assert_eq!(Charset::Mono.next(), Charset::Blocks);
    }

    #[test]
    fn ansi256_mapping() {
        assert_eq!(ansi256([0, 0, 0]), 16);
        assert_eq!(ansi256([255, 0, 0]), 196);
        assert_eq!(ansi256([255, 255, 255]), 231);
        assert!((232..=255).contains(&ansi256([128, 128, 128])));
    }
}
