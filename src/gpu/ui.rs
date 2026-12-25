//! Flat things drawn over the 3D picture: menu and status text from a font
//! atlas, the crosshair and small pictures (minimap).

use crate::term::TextLayer;
use bytemuck::{Pod, Zeroable};

pub const FONT: &[u8] = include_bytes!("../../assets/font.bin");
const CHARS: &str = include_str!("../../assets/font.txt");
/// Atlas layout, as written by tools/make_font.py.
const COLS: usize = 16;
const CELL: (usize, usize) = (18, 36);
pub const ATLAS: (u32, u32) = ((COLS * CELL.0) as u32, (FONT.len() / (COLS * CELL.0)) as u32);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct UiVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    col: [u8; 4],
    kind: u32,
}

/// Place of a character in the font atlas (unknown ones show as `?`).
pub fn font_index(ch: char) -> u32 {
    CHARS.chars().position(|c| c == ch).unwrap_or(31) as u32
}

/// Character grid for a window: cell size in pixels and columns x rows.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub cw: f32,
    pub ch: f32,
    pub cols: usize,
    pub rows: usize,
}

impl Grid {
    pub fn new(w: u32, h: u32) -> Grid {
        let ch = (h as f32 / 36.0).clamp(15.0, 40.0).round();
        let cw = (ch * 0.5).round();
        Grid {
            cw,
            ch,
            cols: (w as f32 / cw) as usize,
            // The last row is the status bar.
            rows: ((h as f32 / ch) as usize).saturating_sub(1),
        }
    }
}

pub struct Ui {
    size: (f32, f32),
    pub grid: Grid,
    pub v: Vec<UiVertex>,
    glyphs: Vec<char>,
}

impl Ui {
    pub fn new() -> Ui {
        Ui {
            size: (1.0, 1.0),
            grid: Grid::new(640, 480),
            v: Vec::new(),
            glyphs: CHARS.chars().collect(),
        }
    }

    pub fn begin(&mut self, w: u32, h: u32) {
        self.size = (w as f32, h as f32);
        self.grid = Grid::new(w, h);
        self.v.clear();
    }

    #[allow(clippy::too_many_arguments)]
    fn quad(&mut self, x: f32, y: f32, w: f32, h: f32, uv: [f32; 4], col: [u8; 4], kind: u32) {
        let nx = |x: f32| x / self.size.0 * 2.0 - 1.0;
        let ny = |y: f32| 1.0 - y / self.size.1 * 2.0;
        let v = |a: f32, b: f32| UiVertex {
            pos: [nx(x + w * a), ny(y + h * b)],
            uv: [uv[0] + (uv[2] - uv[0]) * a, uv[1] + (uv[3] - uv[1]) * b],
            col,
            kind,
        };
        let q = [v(0.0, 0.0), v(0.0, 1.0), v(1.0, 1.0), v(1.0, 0.0)];
        self.v.extend([q[0], q[1], q[2], q[0], q[2], q[3]]);
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, col: [u8; 4]) {
        self.quad(x, y, w, h, [0.0; 4], col, 0);
    }

    /// The minimap texture.
    pub fn picture(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.quad(x, y, w, h, [0.0, 0.0, 1.0, 1.0], [255; 4], 2);
    }

    fn glyph(&mut self, x: f32, y: f32, ch: char, fg: [u8; 3]) {
        if ch == ' ' {
            return;
        }
        // Unknown characters show as `?`.
        let i = self.glyphs.iter().position(|&c| c == ch).unwrap_or(31);
        let (u, v) = ((i % COLS * CELL.0) as f32, (i / COLS * CELL.1) as f32);
        let (aw, ah) = (ATLAS.0 as f32, ATLAS.1 as f32);
        let uv = [
            (u + 0.5) / aw,
            (v + 0.5) / ah,
            (u + CELL.0 as f32 - 0.5) / aw,
            (v + CELL.1 as f32 - 0.5) / ah,
        ];
        let g = self.grid;
        self.quad(x, y, g.cw, g.ch, uv, [fg[0], fg[1], fg[2], 255], 1);
    }

    /// Text cells laid out like in the terminal.
    pub fn layer(&mut self, l: &TextLayer) {
        let g = self.grid;
        let pos = |k: usize| ((k % l.cols) as f32 * g.cw, (k / l.cols) as f32 * g.ch);
        for (k, bg) in l
            .cells
            .iter()
            .enumerate()
            .filter_map(|(k, c)| Some((k, c.as_ref()?.bg?)))
        {
            let (x, y) = pos(k);
            self.rect(x, y, g.cw, g.ch, [bg[0], bg[1], bg[2], 235]);
        }
        for (k, c) in l.cells.iter().enumerate().filter_map(|(k, c)| Some((k, c.as_ref()?))) {
            let (x, y) = pos(k);
            self.glyph(x, y, c.ch, c.fg.unwrap_or([230; 3]));
        }
    }

    pub fn status(&mut self, text: &str) {
        let g = self.grid;
        let y = self.size.1 - g.ch;
        self.rect(0.0, y, self.size.0, g.ch, [14, 18, 28, 190]);
        for (k, ch) in text.chars().take(g.cols).enumerate() {
            self.glyph(k as f32 * g.cw, y, ch, [232, 236, 244]);
        }
    }

    pub fn crosshair(&mut self) {
        let (cx, cy) = ((self.size.0 * 0.5).round(), (self.size.1 * 0.5).round());
        let (gap, len) = (5.0, 7.0);
        for (dark, t) in [(true, 4.0), (false, 2.0)] {
            let e = if dark { 1.0 } else { 0.0 };
            let col = if dark { [0, 0, 0, 110] } else { [255, 255, 255, 230] };
            self.rect(cx + gap - e, cy - t * 0.5, len + 2.0 * e, t, col);
            self.rect(cx - gap - len - e, cy - t * 0.5, len + 2.0 * e, t, col);
            self.rect(cx - t * 0.5, cy + gap - e, t, len + 2.0 * e, col);
            self.rect(cx - t * 0.5, cy - gap - len - e, t, len + 2.0 * e, col);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_font_has_every_character_the_game_uses() {
        let chars: Vec<char> = CHARS.chars().collect();
        assert_eq!(chars[31], '?');
        assert!(FONT.len() / (CELL.0 * CELL.1) >= chars.len());
        for c in "│┌┐└┘─↑↗→↘↓↙←↖♥·★☆ <>%".chars() {
            assert!(chars.contains(&c), "missing {c}");
        }
    }

    #[test]
    fn grids_fit_the_window() {
        for (w, h) in [(640, 360), (1280, 720), (3840, 2160)] {
            let g = Grid::new(w, h);
            assert!((g.rows + 1) as f32 * g.ch <= h as f32 && g.cols as f32 * g.cw <= w as f32);
            assert!(g.cols >= 78, "{w}x{h}: {g:?}");
        }
    }
}
