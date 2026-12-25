//! Tyre tracks and footprints: a map of how much the ground has been pressed
//! down. Cars and people stamp it, and it slowly fills in again.

use crate::math::*;

/// Largest side of the map in cells, so it always fits in a GPU texture.
const MAX_CELLS: usize = 4096;

pub struct Tracks {
    pub w: usize,
    pub h: usize,
    /// Size of a cell in metres.
    pub cell: f32,
    pub data: Vec<u8>,
    /// Next row to fade.
    row: usize,
}

impl Tracks {
    pub fn new(size: V2) -> Tracks {
        let cell = (size.x.max(size.z) / MAX_CELLS as f32).max(0.25);
        let (w, h) = ((size.x / cell).ceil() as usize, (size.z / cell).ceil() as usize);
        Tracks {
            w,
            h,
            cell,
            data: vec![0; w * h],
            row: 0,
        }
    }

    /// How pressed down the ground is at a point, 0..1.
    pub fn at(&self, x: f32, z: f32) -> f32 {
        let (i, j) = (x / self.cell, z / self.cell);
        if i < 0.0 || j < 0.0 || i as usize >= self.w || j as usize >= self.h {
            return 0.0;
        }
        self.data[j as usize * self.w + i as usize] as f32 / 255.0
    }

    pub fn stamp(&mut self, p: V2, depth: u8) {
        let (i, j) = (p.x / self.cell, p.z / self.cell);
        if i >= 0.0 && j >= 0.0 && (i as usize) < self.w && (j as usize) < self.h {
            let c = &mut self.data[j as usize * self.w + i as usize];
            *c = (*c).max(depth);
        }
    }

    /// Press down a line from `a` to `b`, for a wheel that rolled that far.
    pub fn line(&mut self, a: V2, b: V2, depth: u8) {
        let d = b - a;
        let len = d.len();
        if len > 6.0 {
            return; // the car was moved, it didn't drive there
        }
        let n = (len / (self.cell * 0.5)).ceil().max(1.0) as i32;
        for k in 0..=n {
            self.stamp(a + d * (k as f32 / n as f32), depth);
        }
    }

    /// Fade a few rows; `rows` per call decides how long tracks last.
    pub fn fade(&mut self, rows: usize) {
        for _ in 0..rows.min(self.h) {
            let at = self.row * self.w;
            for c in &mut self.data[at..at + self.w] {
                *c = c.saturating_sub(1);
            }
            self.row = (self.row + 1) % self.h;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheels_leave_connected_lines_that_fade() {
        let mut t = Tracks::new(v2(64.0, 64.0));
        t.line(v2(10.0, 10.0), v2(14.0, 11.0), 200);
        for k in 0..=20 {
            let p = v2(10.0, 10.0) + v2(4.0, 1.0) * (k as f32 / 20.0);
            assert!(t.at(p.x, p.z) > 0.7, "gap at {p:?}");
        }
        assert_eq!(t.at(30.0, 30.0), 0.0);
        assert_eq!(t.at(-5.0, 900.0), 0.0, "outside the map");
        for _ in 0..200 {
            t.fade(t.h);
        }
        assert_eq!(t.at(10.0, 10.0), 0.0);
    }

    #[test]
    fn huge_maps_stay_within_the_texture_limit() {
        let t = Tracks::new(v2(4096.0, 4096.0));
        assert!(t.w <= MAX_CELLS && t.h <= MAX_CELLS);
    }
}
