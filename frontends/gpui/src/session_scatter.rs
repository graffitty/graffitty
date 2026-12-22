//! Fly Away's departure: Godot's flat-2d letters and dust, flying in 3D.
//!
//! Every formula mirrors one in the Godot app so both frontends move each
//! piece the same way:
//! - `scatter_motion.gdshaderinc`, `dust_motion.gdshaderinc` and
//!   `cell_shatter.gdshader`: clocks, wind, spin, fade, dust and prisms.
//! - `CellShatter.gd`: release ranks and letter runs.
//! - `DustPieces.gd`: the letters/dust split and dust fragments.
//! - `FlightOverlay3D.gd`: the camera (10 units away, 40° vertical FOV).
//! - `TabTransition2D.gd`: pane backings fade and shrink 6% over 30%.

pub use graffitty_scene_core::scatter_motion::{
    ARRIVAL, DEPARTURE, arrival, clock, drift, opacity, retire_flight,
    retire_progress, spin, travel, wind,
};

/// FlightOverlay3D: camera distance and vertical field of view.
pub const DISTANCE: f32 = 10.;
pub const FOV_DEGREES: f32 = 40.;
pub const NEAR: f32 = 0.05;
/// TerminalWorld.TAB_FX_THICKNESS, in cell heights.
pub const THICKNESS: f32 = 0.16;
/// Effects.gd scene.session_switch defaults.
pub const DUST_PARTICLES: usize = 32768;
pub const SPARSE_RATIO: f32 = 0.5;
pub const DENSE_RATIO: f32 = 0.1;
pub const DENSE_COUNT: usize = 1200;

pub fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn dust_hash(p: [f32; 2]) -> f32 {
    fract((p[0] * 127.1 + p[1] * 311.7).sin() * 43758.5453)
}

pub fn dust_turbulence(flight: f32, seed: f32) -> [f32; 2] {
    let t = flight.max(0.);
    let drag = 1. - (-2.5 * t).exp();
    let phase = [seed * 6.2831853, seed * 17.1];
    let curl = [(phase[0] + 2.4 * t).sin() - phase[0].sin(), (phase[1] + 1.7 * t).sin() - phase[1].sin()];
    [
        curl[0] * drag * 0.012 + (seed - 0.5) * 0.009 * drag,
        curl[1] * drag * 0.012 + 0.004 * t * t,
    ]
}

pub fn chunk_random(value: f32) -> [f32; 4] {
    let mut p = [0.1031, 0.1030, 0.0973, 0.1099].map(|k: f32| fract(value * k));
    let [x, y, z, w] = p;
    // dot(p, p.wzxy + 33.33)
    let d = x * (w + 33.33) + y * (z + 33.33) + z * (x + 33.33) + w * (y + 33.33);
    p = p.map(|v| v + d);
    let [x, y, z, w] = p;
    [fract((x + y) * z), fract((x + z) * y), fract((y + z) * w), fract((z + w) * x)]
}

/// Godot's RandomNumberGenerator: PCG32 (XSH RR) with Godot's default
/// stream, `seed`, `randi` and `randi_range`.
pub struct Random {
    state: u64,
    inc: u64,
}
impl Random {
    const DEFAULT_INC: u64 = 1442695040888963407;
    /// `rng.seed = seed`: pcg32_srandom_r with the default stream.
    pub fn new(seed: u64) -> Self {
        let mut rng = Self { state: 0, inc: (Self::DEFAULT_INC << 1) | 1 };
        rng.randi();
        rng.state = rng.state.wrapping_add(seed);
        rng.randi();
        rng
    }
    /// `rng.randomize()`: any seed will do.
    pub fn randomized() -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Self::new(now.map_or(0, |d| d.as_nanos() as u64))
    }
    pub fn randi(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(6364136223846793005).wrapping_add(self.inc);
        let shifted = (((old >> 18) ^ old) >> 27) as u32;
        shifted.rotate_right((old >> 59) as u32)
    }
    /// pcg32_boundedrand_r: unbiased, rejecting below 2³² mod bound.
    fn bounded(&mut self, bound: u32) -> u32 {
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let r = self.randi();
            if r >= threshold {
                return r % bound;
            }
        }
    }
    /// `randi_range(from, to)`, inclusive. Equal ends draw nothing.
    pub fn range(&mut self, from: i64, to: i64) -> i64 {
        if from == to {
            return from;
        }
        let (low, high) = (from.min(to), from.max(to));
        self.bounded((high - low + 1) as u32) as i64 + low
    }
    fn shuffle(&mut self, order: &mut [usize]) {
        for i in (1..order.len()).rev() {
            order.swap(i, self.range(0, i as i64) as usize);
        }
    }
}

const MURMUR_SEED: u32 = 0x7F07C65;
fn murmur(input: u32, seed: u32) -> u32 {
    let k = input.wrapping_mul(0xcc9e2d51).rotate_left(15).wrapping_mul(0x1b873593);
    (seed ^ k).rotate_left(13).wrapping_mul(5).wrapping_add(0xe6546b64)
}
fn fmix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85ebca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2ae35);
    h ^ (h >> 16)
}

/// GDScript `hash()` of an Array of Vector4i(column, row, span, rows):
/// Array::recursive_hash over each Vector4i's murmur3 hash.
pub fn godot_hash(cells: &[Cell]) -> u32 {
    const ARRAY: u32 = 28; // Variant::ARRAY
    let mut h = murmur(ARRAY, MURMUR_SEED);
    for cell in cells {
        let parts = [cell.column, cell.row, cell.span, cell.rows];
        let item = fmix(parts.iter().fold(MURMUR_SEED, |h, &v| murmur(v as u32, h)));
        h = murmur(item, h);
    }
    fmix(h)
}

/// CellShatter.release_ranks: a random first 20% from the half the wind
/// leaves from (right half when `side` is 1), then the rest mixed.
pub fn release_ranks(positions: &[f32], rng: &mut Random, side: f32) -> Vec<f32> {
    let count = positions.len();
    if count == 0 {
        return Vec::new();
    }
    let x = |i: usize| if side < 0. { -positions[i] } else { positions[i] };
    let mut order: Vec<usize> = (0..count).collect();
    rng.shuffle(&mut order);
    let (left, right) = (0..count).fold((x(0), x(0)), |(l, r), i| (l.min(x(i)), r.max(x(i))));
    let midpoint = (left + right) * 0.5;
    let first_count = if count == 1 { 1 } else { (count + 2) / 5 };
    let mut first = Vec::new();
    let mut remaining = Vec::new();
    for i in order {
        if x(i) >= midpoint && first.len() < first_count {
            first.push(i);
        } else {
            remaining.push(i);
        }
    }
    rng.shuffle(&mut remaining);
    let mut ranks = vec![0.; count];
    let offset = if count > 1 { 0.5 } else { 0. };
    for (place, i) in first.into_iter().chain(remaining).enumerate() {
        ranks[i] = (place as f32 + offset) / count as f32;
    }
    ranks
}

/// DustPieces.flying_ratio: sparse screens keep more whole letters.
pub fn flying_ratio(count: usize, sparse: f32, dense: f32, dense_count: usize) -> f32 {
    let full = (dense_count as f32).max(1.);
    mix(sparse, dense, smoothstep(full * 0.05, full, count as f32))
}

/// DustPieces.letters: exactly round(n · ratio) cells, seeded by the cells'
/// own Godot hash so the same capture always splits the same way.
pub fn letters(cells: &[Cell], ratio: f32) -> Vec<bool> {
    let count = cells.len();
    let rng = &mut Random::new(godot_hash(cells) as u64);
    let mut remaining = (count as f32 * ratio.clamp(0., 1.)).round() as usize;
    (0..count)
        .map(|i| {
            let keep = remaining > 0 && rng.range(0, (count - i - 1) as i64) < remaining as i64;
            remaining -= keep as usize;
            keep
        })
        .collect()
}

/// DustPieces.particles: fragments per dust letter, at least 2×2.
pub fn fragment_grid(budget: usize, occupied: usize, cell: [f32; 2]) -> (usize, usize) {
    let per_letter = (budget / occupied.max(1)).clamp(4, 64);
    let columns = ((per_letter as f32 * cell[0] / cell[1]).sqrt().floor() as usize).max(2);
    (columns, (per_letter / columns).max(2))
}

/// A flight cut, as Godot's Vector4i: column, row, column span, row span.
/// Cuts joined through ink can start left of or above the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub column: i32,
    pub row: i32,
    pub span: i32,
    pub rows: i32,
}

impl Cell {
    /// One row of `span` columns.
    pub fn new(column: i32, row: i32, span: i32) -> Self {
        Self { column, row, span, rows: 1 }
    }
}

/// CellShatter.limit_layers: more than `maximum` short runs become coarse
/// ScatterBlocks; 0 keeps the fine cuts.
pub fn limit_blocks(cells: Vec<Cell>, maximum: usize) -> Vec<Cell> {
    if maximum == 0 || cells.len() <= maximum {
        return cells;
    }
    if cells.len() <= maximum * 3 && cell_runs(&cells, 3).len() <= maximum {
        return cells;
    }
    blocks(&cells, maximum)
}

/// ScatterBlocks.build: fixed spatial bins over the cells' bounds, never
/// bisecting a wide glyph.
pub fn blocks(cells: &[Cell], maximum: usize) -> Vec<Cell> {
    if cells.is_empty() {
        return Vec::new();
    }
    let maximum = maximum.max(1) as i32;
    let left = cells.iter().map(|c| c.column).min().unwrap_or(0);
    let top = cells.iter().map(|c| c.row).min().unwrap_or(0);
    let right = cells.iter().map(|c| c.column + c.span).max().unwrap_or(0);
    let bottom = cells.iter().map(|c| c.row + c.rows.max(1)).max().unwrap_or(0);
    let (width, height) = (right - left, bottom - top);
    // Terminal cells are roughly twice as tall as they are wide.
    let columns = ((maximum as f32 * width as f32 / (height * 2) as f32).sqrt().ceil() as i32).clamp(1, width.min(maximum).max(1));
    let rows = height.min((maximum / columns).max(1));
    let mut cuts = vec![false; width as usize];
    for i in 1..columns {
        cuts[(width * i / columns) as usize] = true;
    }
    for cell in cells {
        for x in cell.column + 1..cell.column + cell.span {
            cuts[(x - left) as usize] = false;
        }
    }
    let mut edges = vec![left];
    edges.extend((0..width).filter(|x| cuts[*x as usize]).map(|x| left + x));
    edges.push(right);
    let mut row_cuts = vec![false; height as usize];
    for i in 1..rows {
        row_cuts[(height * i / rows) as usize] = true;
    }
    for cell in cells {
        for y in cell.row + 1..cell.row + cell.rows {
            row_cuts[(y - top) as usize] = false;
        }
    }
    let mut out = Vec::new();
    let mut y0 = top;
    for y1 in top + 1..=bottom {
        if y1 < bottom && !row_cuts[(y1 - top) as usize] {
            continue;
        }
        for pair in edges.windows(2) {
            out.push(Cell { column: pair[0], row: y0, span: pair[1] - pair[0], rows: y1 - y0 });
        }
        y0 = y1;
    }
    out
}

/// CellShatter.cell_runs: adjacent one-row letters join, up to `columns`.
pub fn cell_runs(cells: &[Cell], columns: i32) -> Vec<Cell> {
    let mut runs: Vec<Cell> = Vec::new();
    for cell in cells {
        let width = cell.span.max(1);
        let height = cell.rows.max(1);
        if height == 1
            && columns > 0
            && let Some(last) = runs.last_mut()
            && last.rows == 1
            && last.row == cell.row
            && last.column + last.span == cell.column
            && last.span < columns
        {
            last.span += width;
            continue;
        }
        runs.push(Cell { span: width, rows: height, ..*cell });
    }
    runs
}

/// FlightOverlay3D's camera, in window logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub window: [f32; 2],
    pub view: Option<graffitty_scene_core::world_sheet::FlightView>,
}
impl Camera {
    pub fn new(window: [f32; 2]) -> Self {
        Self { window, view: None }
    }

    pub fn unit(&self) -> f32 {
        2. * DISTANCE * (FOV_DEGREES.to_radians() * 0.5).tan() / self.window[1].max(1.)
    }
    /// A window point on the sheet, relative to the eye (camera space).
    /// Frame loops use [`Self::eye_space_in`] with one `unit` per frame.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn eye_space(&self, point: [f32; 2]) -> [f32; 3] {
        self.eye_space_in(self.unit(), point)
    }
    /// [`Self::eye_space`] with `unit` already computed, for callers that map
    /// several points of one frame.
    pub(crate) fn eye_space_in(&self, unit: f32, [x, y]: [f32; 2]) -> [f32; 3] {
        let point = [(x - self.window[0] * 0.5) * unit, (self.window[1] * 0.5 - y) * unit, -DISTANCE];
        self.view.as_ref().map_or(point, |view| view.eye(point))
    }
    /// Window pixels per (eye-space unit / depth).
    pub fn focal(&self) -> f32 {
        self.window[1] * 0.5 / (FOV_DEGREES.to_radians() * 0.5).tan()
    }
    /// Projects an eye-space point; None at or behind the near plane. The
    /// Metal pass does the same in clip space.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn project(&self, [x, y, z]: [f32; 3]) -> Option<[f32; 2]> {
        let depth = -z;
        (depth > NEAR).then(|| {
            let f = self.focal();
            [self.window[0] * 0.5 + x / depth * f, self.window[1] * 0.5 - y / depth * f]
        })
    }
}

type V3 = [f32; 3];
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: V3, k: f32) -> V3 {
    a.map(|v| v * k)
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn normalize(a: V3) -> V3 {
    scale(a, 1. / dot(a, a).sqrt().max(1e-12))
}
/// Rodrigues rotation, as cell_shatter's `rotate_piece`.
pub fn rotate(value: V3, axis: V3, angle: f32) -> V3 {
    rotate_by(value, axis, angle.sin_cos())
}
/// [`rotate`] with the angle's `(sin, cos)` already computed, for several
/// vectors turned by one angle.
pub(crate) fn rotate_by(value: V3, axis: V3, (s, c): (f32, f32)) -> V3 {
    add(add(scale(value, c), scale(cross(axis, value), s)), scale(axis, dot(axis, value) * (1. - c)))
}

/// One flying piece, measured in window logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    /// Where it rests on screen (already shrunk with its pane backing).
    pub rect: [f32; 4],
    /// Where its ink sits in the captured glyph texture.
    pub source: [f32; 4],
    /// Release order in [0, 1).
    pub rank: f32,
    /// Its centre in the pane's terminal texture: pixels for dust, UV for letters.
    pub seed_at: [f32; 2],
    /// Its centre on the workspace sheet, in [0, 1].
    pub sheet_uv: [f32; 2],
}

/// One vertex for the Metal pass. `clip` is the camera-space point; the
/// pass projects it. Prism fields are zero for dust and resting letters.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub eye: [f32; 3],
    pub fade: f32,
    pub uv: [f32; 2],
    pub chunked: f32,
    pub volume_depth: f32,
    pub bounds: [f32; 4],
    pub volume_point: [f32; 3],
    pub face_index: f32,
    pub volume_ray: [f32; 3],
    pub _pad: f32,
}

/// The six faces of CellShatter.enable_flight_volume's prism; corners are
/// (u, v, depth) and the face's index is its slot here.
const FACES: [[[f32; 3]; 4]; 6] = [
    [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]],
    [[0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]],
    [[0., 0., 0.], [0., 1., 0.], [0., 1., 1.], [0., 0., 1.]],
    [[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]],
    [[0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]],
    [[0., 1., 0.], [1., 1., 0.], [1., 1., 1.], [0., 1., 1.]],
];

/// The piece's plane in eye space: centre, one-piece right and down vectors.
fn plane(camera: &Camera, rect: [f32; 4]) -> (V3, V3, V3) {
    let [x, y, w, h] = rect;
    // One unit for the three points: it depends only on the window.
    let unit = camera.unit();
    let origin = camera.eye_space_in(unit, [x, y]);
    let right = sub(camera.eye_space_in(unit, [x + w, y]), origin);
    let down = sub(camera.eye_space_in(unit, [x, y + h]), origin);
    (add(origin, add(scale(right, 0.5), scale(down, 0.5))), right, down)
}

/// cell_shatter's dust branch: corners in eye space and the piece's fade.
pub fn dust_corners(camera: &Camera, piece: &Piece, progress: f32, side: f32) -> ([V3; 4], f32) {
    let flight = clock(progress, piece.rank);
    let random = dust_hash(piece.seed_at);
    let (centre, right, down) = plane(camera, piece.rect);
    let normal = normalize(cross(right, down));
    let depth = (-centre[2]).max(1e-5);
    let jitter = [0.5 + (random - 0.5) * 0.16, 0.5 + (fract(random * 13.7) - 0.5) * 0.16];
    let w = wind(piece.sheet_uv, jitter);
    let offset = [centre[0] / depth, -centre[1] / depth];
    let mut displacement = travel(flight, offset, w, drift(piece.sheet_uv, jitter, w), side);
    let turbulence = dust_turbulence(flight, random);
    displacement[0] += turbulence[0] * side;
    displacement[1] += turbulence[1];
    let shift = [displacement[0] * depth, -displacement[1] * depth, displacement[2] * depth];
    let angle = flight * (random - 0.5) * 2.4;
    let shrink = (1. - 1.5 * flight).max(0.015);
    let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[u, v]: [f32; 2]| {
        let relative = scale(add(scale(right, u - 0.5), scale(down, v - 0.5)), shrink);
        add(add(centre, rotate(relative, normal, angle)), shift)
    });
    (corners, opacity(flight) * (1. - smoothstep(0.35, 0.85, flight)))
}

/// cell_shatter's chunked letter branch, with its thickness prism. Returns
/// 24 vertices: four per face, faces in `FACES` order.
pub fn letter_vertices(camera: &Camera, piece: &Piece, flight: f32, side: f32) -> [Vertex; 24] {
    let (centre, right, down) = plane(camera, piece.rect);
    let normal = normalize(cross(right, down));
    let hashed = piece.seed_at[0] * 127.1 + piece.seed_at[1] * 311.7;
    let random_a = chunk_random(hashed);
    let random_b = chunk_random(hashed + 19.17);
    let spin_axis = normalize([random_b[0] * 2. - 1. + 1e-5, random_b[1] * 2. - 1. + 1e-5, random_b[2] * 2. - 1. + 1e-5]);
    let seeds = [random_b[3], random_a[1], random_b[0]];
    let jitter = [random_b[0], random_b[1]];
    let depth = (-centre[2]).max(1e-5);
    let w = wind(piece.sheet_uv, jitter);
    let d = travel(flight, [centre[0] / depth, -centre[1] / depth], w, drift(piece.sheet_uv, jitter, w), side);
    let shift = [d[0] * depth, -d[1] * depth, d[2] * depth];
    let angle = spin(flight, seeds);
    let fade = opacity(flight);
    let volume = smoothstep(0., 0.06, flight);
    // One spin for the three axes, and each edge's length measured once.
    let turn = angle.sin_cos();
    let (right_len, down_len) = (dot(right, right).sqrt(), dot(down, down).sqrt());
    let spun_normal = rotate_by(normal, spin_axis, turn);
    let spun_right = rotate_by(scale(right, 1. / right_len.max(1e-12)), spin_axis, turn);
    let spun_down = rotate_by(scale(down, 1. / down_len.max(1e-12)), spin_axis, turn);
    let volume_depth = down_len * THICKNESS * volume;
    // Each of the eight prism corners belongs to three faces.
    let corners: [(_, _); 8] = std::array::from_fn(|index| {
        let [u, v, z] = [index & 1, (index >> 1) & 1, index >> 2].map(|n| n as f32 - 0.5);
        let offset = add(scale(spun_right, right_len * u), scale(spun_down, down_len * v));
        let eye = add(add(centre, shift), add(offset, scale(spun_normal, volume_depth * z)));
        let ray = [
            dot(eye, spun_right) / right_len.max(1e-6),
            dot(eye, spun_down) / down_len.max(1e-6),
            dot(eye, spun_normal) / volume_depth.max(1e-6),
        ];
        (eye, ray)
    });
    let mut out = [Vertex::default(); 24];
    for (face, face_corners) in FACES.iter().enumerate() {
        for (k, &[u, v, z]) in face_corners.iter().enumerate() {
            let (eye, ray) = corners[u as usize + 2 * v as usize + 4 * z as usize];
            let [sx, sy, sw, sh] = piece.source;
            out[face * 4 + k] = Vertex {
                eye,
                fade: if volume_depth <= 1e-6 && face > 0 { 0. } else { fade },
                uv: [sx + u * sw, sy + v * sh],
                chunked: 1.,
                volume_depth,
                bounds: piece.source,
                volume_point: [u, v, z],
                face_index: face as f32,
                volume_ray: ray,
                _pad: 0.,
            };
        }
    }
    out
}

/// Godot's `flight_grid.rs`: fixed cuts in the foreground snapshot. A cut
/// through ink joins the cells on both sides, before the whole-letter/dust
/// split is chosen. Pieces then sample their cut of the snapshot as drawn.
pub mod cuts {
    use super::Cell;
    use std::collections::{BTreeMap, HashMap};

    /// A cell rectangle: column, row, columns, rows.
    type Rect = [i32; 4];

    fn merge(a: Rect, b: Rect) -> Rect {
        let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
        let (right, bottom) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
        [x, y, right - x, bottom - y]
    }

    /// One cut and the character that owns it (FlightPiece).
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Piece {
        pub cell: Cell,
        pub cp: u32,
    }

    pub struct FlightGrid {
        origin: [f32; 2],
        step: [f32; 2],
        ascent: f32,
        cells: Vec<Piece>,
        // Only overhangs need a lookup. Ordinary cells follow the VT's width.
        overhangs: HashMap<[i32; 2], Rect>,
    }

    impl FlightGrid {
        /// `origin` is the grid's top-left corner, `step` one cell and
        /// `ascent` the baseline's depth below a cell's top.
        pub fn new(origin: [f32; 2], step: [f32; 2], ascent: f32) -> Self {
            Self { origin, step, ascent, cells: Vec::new(), overhangs: HashMap::new() }
        }

        /// An occupied cell, in drawing order; `cp` 0 is the cursor.
        pub fn cell(&mut self, column: i32, row: i32, width: i32, cp: u32) {
            self.cells.push(Piece { cell: Cell::new(column, row, width), cp });
        }

        /// A glyph drawn with its pen at `baseline` covered `ink` (x, y,
        /// width, height), all in the grid's pixels.
        pub fn ink(&mut self, baseline: [f32; 2], ink: [f32; 4]) {
            if ink[2] <= 0. || ink[3] <= 0. {
                return;
            }
            let head = [
                ((baseline[0] - self.origin[0]) / self.step[0]).round() as i32,
                ((baseline[1] - self.origin[1] - self.ascent) / self.step[1]).round() as i32,
            ];
            let start = [0, 1].map(|i| (((ink[i] - self.origin[i]) / self.step[i]).floor() as i32).min(head[i]));
            let end = [0, 1].map(|i| (((ink[i] + ink[i + 2] - self.origin[i]) / self.step[i]).ceil() as i32).max(head[i] + 1));
            if end[0] - start[0] != 1 || end[1] - start[1] != 1 {
                let rect = [start[0], start[1], end[0] - start[0], end[1] - start[1]];
                self.overhangs.entry(head).and_modify(|r| *r = merge(*r, rect)).or_insert(rect);
            }
        }

        /// Cells drawn, before cuts join (DustPieces' occupied count).
        pub fn occupied_count(&self) -> usize {
            self.cells.len()
        }

        pub fn pieces(self) -> Vec<Piece> {
            // Each occupied row indexes disjoint intervals by their left edge.
            // Absorb colliding owners before inserting the union.
            let mut rows = HashMap::<i32, BTreeMap<i32, usize>>::new();
            let mut pieces: Vec<Option<Piece>> = Vec::with_capacity(self.cells.len());
            for mut piece in self.cells {
                let at = [piece.cell.column, piece.cell.row];
                let mut rect = [piece.cell.column, piece.cell.row, piece.cell.span, piece.cell.rows];
                if let Some(overhang) = self.overhangs.get(&at) {
                    rect = merge(rect, *overhang);
                }
                loop {
                    let overlap = (rect[1]..rect[1] + rect[3]).find_map(|y| {
                        // Of intervals starting before our right edge, only the
                        // rightmost can intersect.
                        let (_, &i) = rows.get(&y)?.range(..rect[0] + rect[2]).next_back()?;
                        let other = pieces[i]?.cell;
                        (other.column + other.span > rect[0]).then_some(i)
                    });
                    let Some(i) = overlap else { break };
                    let previous = pieces[i].take().unwrap();
                    let p = previous.cell;
                    for y in p.row..p.row + p.rows {
                        rows.get_mut(&y).unwrap().remove(&p.column);
                    }
                    rect = merge(rect, [p.column, p.row, p.span, p.rows]);
                    if piece.cp <= 32 {
                        piece = previous;
                    }
                }
                piece.cell = Cell { column: rect[0], row: rect[1], span: rect[2], rows: rect[3] };
                for y in rect[1]..rect[1] + rect[3] {
                    rows.entry(y).or_default().insert(rect[0], pieces.len());
                }
                pieces.push(Some(piece));
            }
            pieces.into_iter().flatten().collect()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        // 10 × 20 px cells from (4, 4), baseline 16 px down.
        fn grid() -> FlightGrid {
            FlightGrid::new([4., 4.], [10., 20.], 16.)
        }
        fn pen(column: i32, row: i32) -> [f32; 2] {
            [4. + column as f32 * 10., 4. + row as f32 * 20. + 16.]
        }
        fn rects(pieces: &[Piece]) -> Vec<[i32; 4]> {
            pieces.iter().map(|p| [p.cell.column, p.cell.row, p.cell.span, p.cell.rows]).collect()
        }

        #[test]
        fn every_cell_is_its_own_cut() {
            let mut cuts = grid();
            for (column, cp) in [(0, 'a'), (1, 'b'), (3, '世')] {
                cuts.cell(column, 0, if cp == '世' { 2 } else { 1 }, cp as u32);
                let at = pen(column, 0);
                // Ink inside its own cell (or both cells of a wide one).
                cuts.ink(at, [at[0] + 1., at[1] - 12., if cp == '世' { 18. } else { 8. }, 15.]);
            }
            cuts.cell(2, 1, 1, 'c' as u32);
            assert_eq!(cuts.occupied_count(), 4);
            assert_eq!(rects(&cuts.pieces()), [[0, 0, 1, 1], [1, 0, 1, 1], [3, 0, 2, 1], [2, 1, 1, 1]]);
        }

        #[test]
        fn a_cut_through_ink_joins_the_cells() {
            let mut cuts = grid();
            for column in 0..4 {
                cuts.cell(column, 0, 1, 'f' as u32);
            }
            // An italic f in column 1 reaches into column 2: one cut.
            let at = pen(1, 0);
            cuts.ink(at, [at[0] - 1. + 2., at[1] - 14., 13., 18.]);
            let pieces = cuts.pieces();
            assert_eq!(rects(&pieces), [[0, 0, 1, 1], [1, 0, 2, 1], [3, 0, 1, 1]]);
        }

        #[test]
        fn overhangs_join_across_rows_and_past_the_grid() {
            let mut cuts = grid();
            cuts.cell(0, 0, 1, 'x' as u32);
            cuts.cell(1, 0, 1, 'y' as u32);
            cuts.cell(1, 1, 1, 'z' as u32);
            cuts.cell(5, 1, 1, 'w' as u32);
            // y's tail reaches the row below, into z's cell; w leans left
            // into the empty column 4.
            let at = pen(1, 0);
            cuts.ink(at, [at[0] + 1., at[1] - 10., 8., 18.]);
            let at = pen(5, 1);
            cuts.ink(at, [at[0] - 6., at[1] - 10., 12., 10.]);
            let pieces = cuts.pieces();
            assert_eq!(rects(&pieces), [[0, 0, 1, 1], [1, 0, 1, 2], [4, 1, 2, 1]]);
            // z absorbs y's piece and keeps its own character.
            assert_eq!(pieces[1].cp, 'z' as u32);
            // Ink above row 0 reaches row -1.
            let mut cuts = grid();
            cuts.cell(0, 0, 1, 'É' as u32);
            let at = pen(0, 0);
            cuts.ink(at, [at[0] + 1., at[1] - 22., 8., 22.]);
            assert_eq!(rects(&cuts.pieces()), [[0, -1, 1, 2]]);
        }

        #[test]
        fn spaces_and_the_cursor_take_the_glyph_they_join() {
            let mut cuts = grid();
            cuts.cell(0, 0, 1, 'W' as u32);
            cuts.cell(1, 0, 1, ' ' as u32);
            let at = pen(0, 0);
            cuts.ink(at, [at[0], at[1] - 14., 13., 14.]);
            // The cursor on an empty cell is its own cut, drawn last.
            cuts.cell(3, 0, 1, 0);
            let pieces = cuts.pieces();
            assert_eq!(pieces, [
                Piece { cell: Cell::new(0, 0, 2), cp: 'W' as u32 },
                Piece { cell: Cell::new(3, 0, 1), cp: 0 },
            ]);
            // A glyph over a space keeps its own identity.
            let mut cuts = grid();
            cuts.cell(0, 0, 1, ' ' as u32);
            cuts.cell(1, 0, 1, 'j' as u32);
            let at = pen(1, 0);
            cuts.ink(at, [at[0] - 4., at[1] - 14., 8., 18.]);
            assert_eq!(cuts.pieces(), [Piece { cell: Cell { column: 0, row: 0, span: 2, rows: 1 }, cp: 'j' as u32 }]);
        }

        #[test]
        fn chained_overlaps_merge_into_one_piece() {
            let mut cuts = grid();
            for column in 0..6 {
                cuts.cell(column, 0, 1, 'm' as u32);
                let at = pen(column, 0);
                // Every glyph reaches 1 px into the next cell.
                cuts.ink(at, [at[0], at[1] - 10., 11., 10.]);
            }
            assert_eq!(rects(&cuts.pieces()), [[0, 0, 7, 1]]);
            // Ink exactly on the cell edge does not join.
            let mut cuts = grid();
            cuts.cell(0, 0, 1, 'n' as u32);
            cuts.cell(1, 0, 1, 'n' as u32);
            let at = pen(0, 0);
            cuts.ink(at, [at[0], at[1] - 10., 10., 10.]);
            assert_eq!(rects(&cuts.pieces()), [[0, 0, 1, 1], [1, 0, 1, 1]]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "{a} != {b}");
    }

    #[test]
    fn coarse_blocks_follow_scatter_blocks() {
        let cells: Vec<Cell> = (0..10).flat_map(|row| (0..40).map(move |column| Cell::new(column, row, 1))).collect();
        assert_eq!(limit_blocks(cells.clone(), 0).len(), 400, "0 keeps the fine cuts");
        let coarse = limit_blocks(cells, 8);
        // ceil(sqrt(8 * 40 / 20)) = 4 columns, 8 / 4 = 2 rows.
        assert_eq!(coarse.len(), 8);
        assert_eq!(coarse[0], Cell { column: 0, row: 0, span: 10, rows: 5 });
        assert_eq!(coarse[7], Cell { column: 30, row: 5, span: 10, rows: 5 });
        // A wide glyph across a cut keeps its columns together.
        let wide = blocks(&[Cell::new(0, 0, 1), Cell::new(9, 0, 2), Cell::new(19, 0, 1)], 4);
        assert!(wide.iter().all(|b| b.column != 10));
    }

    #[test]
    fn dust_noise_matches_the_shader() {
        let p = [3.5_f32, 7.25];
        close(dust_hash(p), fract((p[0] * 127.1 + p[1] * 311.7).sin() * 43758.5453));
        assert_eq!(dust_turbulence(0., 0.3), [0., 0.]);
        let t = dust_turbulence(1., 0.25);
        let drag = 1. - (-2.5_f32).exp();
        close(t[0], (((0.25 * 6.2831853_f32) + 2.4).sin() - (0.25 * 6.2831853_f32).sin()) * drag * 0.012 + (0.25 - 0.5) * 0.009 * drag);
        close(t[1], (((0.25 * 17.1_f32) + 1.7).sin() - (0.25 * 17.1_f32).sin()) * drag * 0.012 + 0.004);
    }

    #[test]
    fn chunk_random_matches_the_glsl_hash() {
        let v = 42.5_f32;
        let mut p = [0.1031_f32, 0.1030, 0.0973, 0.1099].map(|k| fract(v * k));
        // p += dot(p, p.wzxy + 33.33)
        let swizzled = [p[3], p[2], p[0], p[1]];
        let d: f32 = (0..4).map(|i| p[i] * (swizzled[i] + 33.33)).sum();
        p = p.map(|x| x + d);
        // fract((p.xxyz + p.yzzw) * p.zywx)
        let expected = [
            fract((p[0] + p[1]) * p[2]),
            fract((p[0] + p[2]) * p[1]),
            fract((p[1] + p[2]) * p[3]),
            fract((p[2] + p[3]) * p[0]),
        ];
        let got = chunk_random(v);
        for i in 0..4 {
            close(got[i], expected[i]);
        }
    }

    #[test]
    fn release_ranks_lead_from_the_windward_half() {
        let positions: Vec<f32> = (0..100).map(|i| i as f32).collect();
        for side in [1., -1.] {
            let ranks = release_ranks(&positions, &mut Random::new(7), side);
            let mut sorted = ranks.clone();
            sorted.sort_by(f32::total_cmp);
            for (i, r) in sorted.iter().enumerate() {
                close(*r, (i as f32 + 0.5) / 100.);
            }
            // The first 20% all leave from the half the wind blows away from.
            for (i, r) in ranks.iter().enumerate() {
                if *r < 0.2 {
                    assert!(if side > 0. { i >= 50 } else { i <= 49 }, "side {side} index {i}");
                }
            }
        }
        assert_eq!(release_ranks(&[3.], &mut Random::new(1), 1.), vec![0.]);
    }

    #[test]
    fn letters_split_like_dust_pieces() {
        close(flying_ratio(0, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT), 0.5);
        close(flying_ratio(60, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT), 0.5);
        close(flying_ratio(1200, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT), 0.1);
        close(flying_ratio(630, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT), 0.3);
        for n in [0, 1, 7, 333] {
            let cells: Vec<Cell> = (0..n).map(|column| Cell::new(column, 0, 1)).collect();
            let picked = letters(&cells, 0.3);
            assert_eq!(picked.iter().filter(|k| **k).count(), (n as f32 * 0.3).round() as usize);
        }
        // Budget 16384 over 1000 cells: 16 per letter, 11×24 px cells.
        assert_eq!(fragment_grid(16384, 1000, [11., 24.]), (2, 8));
        assert_eq!(fragment_grid(16384, 100, [11., 24.]), (5, 12));
        assert_eq!(fragment_grid(10, 100_000, [11., 24.]), (2, 2));
    }

    // Expected values printed by Godot 4.7.2 (headless) from the same calls.
    #[test]
    fn random_matches_godot() {
        let mut rng = Random::new(7);
        assert_eq!([rng.randi(), rng.randi(), rng.randi(), rng.randi()], [1352667803, 3706616521, 2188350268, 3036842621]);
        let mut rng = Random::new(12345);
        assert_eq!((0..8).map(|_| rng.range(0, 9)).collect::<Vec<_>>(), [6, 7, 1, 0, 6, 9, 1, 8]);
        let mut rng = Random::new(4294967295);
        assert_eq!((0..6).map(|_| rng.range(0, 1000)).collect::<Vec<_>>(), [681, 283, 671, 186, 842, 122]);
        let mut rng = Random::new(7);
        let mut edge: Vec<i64> = (0..5).map(|_| rng.range(3, 3)).collect();
        edge.push(rng.range(5, 2));
        edge.push(rng.range(0, 0));
        assert_eq!(edge, [3, 3, 3, 3, 3, 5, 0]);
        assert_eq!(rng.randi(), 3706616521);
    }

    fn godot_cells() -> Vec<Cell> {
        let mut cells = Vec::new();
        for row in 0..4 {
            for column in 0..9 {
                if (column * 7 + row * 3) % 5 != 0 {
                    cells.push(Cell::new(column, row, 1));
                }
            }
        }
        cells
    }

    #[test]
    fn hash_and_partition_match_godot() {
        assert_eq!(godot_hash(&[]), 4100093049);
        // hash(Vector4i(1, 2, 3, 4)) and hash([Vector4i(1, 2, 3, 4)]).
        let item = fmix([1_u32, 2, 3, 4].iter().fold(MURMUR_SEED, |h, &v| murmur(v, h)));
        assert_eq!(item, 3206438488);
        assert_eq!(fmix(murmur(item, murmur(28, MURMUR_SEED))), 662626022);
        let cells = godot_cells();
        assert_eq!(cells.len(), 28);
        assert_eq!(godot_hash(&cells), 12460847);
        let picked: Vec<usize> = letters(&cells, 0.3).iter().enumerate().filter(|(_, k)| **k).map(|(i, _)| i).collect();
        assert_eq!(picked, [11, 13, 15, 16, 20, 21, 23, 25]);
    }

    #[test]
    fn release_ranks_match_godot() {
        let positions: Vec<f32> = (0..13).map(|i| ((i * 5) % 11) as f32).collect();
        let expect = |got: Vec<f32>, want: [f32; 13]| {
            for (g, w) in got.iter().zip(want) {
                close(*g, w);
            }
        };
        expect(release_ranks(&positions, &mut Random::new(99), 1.), [
            0.4230769, 0.9615384, 0.1153846, 0.5769231, 0.1923077, 0.2692308, 0.0384615,
            0.5, 0.3461539, 0.6538461, 0.7307692, 0.8846154, 0.8076923,
        ]);
        expect(release_ranks(&positions, &mut Random::new(99), -1.), [
            0.4230769, 0.9615384, 0.5, 0.0384615, 0.8846154, 0.2692308, 0.5769231,
            0.1153846, 0.3461539, 0.6538461, 0.7307692, 0.1923077, 0.8076923,
        ]);
        assert_eq!(release_ranks(&[4.], &mut Random::new(3), 1.), vec![0.]);
    }

    #[test]
    fn dust_fragments_stay_within_half_a_cell_and_reach_single_pixels() {
        // The desktop default, Godot's mobile cap (TerminalWorld.MOBILE_DUST_PARTICLES)
        // and a tiny setting, shared by two captures of one to four panes.
        for total in [DUST_PARTICLES, 4096, 64] {
            for panes in 1..=4 {
                let budget = (total / (2 * panes)).max(1);
                for occupied in [1, 10, 100, 1000, 10_000, 100_000] {
                    for cell in [[6., 12.], [8., 16.], [11., 24.], [20., 40.], [12., 12.]] {
                        let (columns, rows) = fragment_grid(budget, occupied, cell);
                        let at = format!("{total} over {panes} panes, {occupied} cells of {cell:?}");
                        assert!(columns >= 2 && rows >= 2, "{at}: a dust letter splits at least 2×2, got {columns}×{rows}");
                        assert!(columns * rows <= 64, "{at}: at most 64 fragments, got {columns}×{rows}");
                    }
                }
            }
        }
        // A sparse screen splits a glyph to about one logical pixel.
        let (columns, rows) = fragment_grid(DUST_PARTICLES / 2, 32, [8., 16.]);
        assert_eq!((columns, rows), (5, 12));
        assert!(8. / columns as f32 <= 2. && 16. / rows as f32 <= 2.);
        // A full 80×25 screen at the mobile cap still splits every glyph 2×2.
        assert_eq!(fragment_grid(4096 / 2, 2000, [8., 16.]), (2, 2));
        assert_eq!(fragment_grid(4096 / 2, 32, [8., 16.]), (5, 12));
    }

    #[test]
    fn letter_runs_never_outgrow_three_columns_and_a_wide_tail() {
        // Two narrow glyphs then a wide one, on two rows.
        let mut cells = Vec::new();
        for row in 0..2 {
            let mut column = 0;
            for i in 0..21 {
                let span = if i % 3 == 2 { 2 } else { 1 };
                cells.push(Cell::new(column, row, span));
                column += span;
            }
        }
        let runs = cell_runs(&cells, 3);
        assert!(runs.iter().all(|run| run.rows == 1 && run.span <= 4), "{runs:?}");
        assert!(runs.iter().any(|run| run.span == 4), "a wide glyph may end a two-column run");
        let covered = |cells: &[Cell]| cells.iter().map(|c| c.span).sum::<i32>();
        assert_eq!(covered(&runs), covered(&cells), "runs cover every glyph once");
    }

    #[test]
    fn joined_letters_fly_in_tiles_of_at_most_24_pixels_at_any_zoom() {
        use graffitty_scene_core::scatter_motion::flight_tiles;
        for step in [[8., 16.], [30., 60.], [120., 240.]] {
            let ascent = step[1] * 0.8;
            let mut grid = cuts::FlightGrid::new([0., 0.], step, ascent);
            for column in 0..6 {
                grid.cell(column, 0, 1, 'm' as u32);
                // Each glyph reaches into the next cell, chaining one long cut.
                let pen = [column as f32 * step[0], ascent];
                grid.ink(pen, [pen[0], pen[1] - step[1] * 0.5, step[0] * 1.1, step[1] * 0.5]);
            }
            let pieces: Vec<Cell> = grid.pieces().into_iter().map(|piece| piece.cell).collect();
            assert_eq!(pieces, [Cell::new(0, 0, 7)]);
            let runs = cell_runs(&pieces, 3);
            assert_eq!(runs, pieces);
            let rect = [0., 0., runs[0].span as f32 * step[0], step[1]];
            let (mut tiles, mut area) = (0, 0.);
            flight_tiles(rect, |[_, _, w, h]| {
                assert!(w <= 24. && h <= 24., "{step:?}: a {w}×{h} tile");
                tiles += 1;
                area += w * h;
            });
            assert!(tiles > 1, "{step:?}: the joined row must not fly as one sheet");
            let whole = rect[2] * rect[3];
            assert!((area - whole).abs() <= whole * 1e-4, "{step:?}: tiles cover the cut once");
        }
    }

    #[test]
    fn letter_runs_join_up_to_three_columns() {
        let cell = |column, row| Cell::new(column, row, 1);
        let tall = Cell { column: 4, row: 0, span: 2, rows: 2 };
        let runs = cell_runs(&[cell(0, 0), cell(1, 0), cell(2, 0), cell(3, 0), tall, cell(6, 0), cell(7, 0), cell(9, 1)], 3);
        // A cut joined across rows never joins a run, nor does its neighbour.
        assert_eq!(runs, vec![
            Cell::new(0, 0, 3),
            Cell::new(3, 0, 1),
            tall,
            Cell::new(6, 0, 2),
            cell(9, 1),
        ]);
        assert_eq!(cell_runs(&[cell(0, 0), cell(1, 0)], 0), vec![cell(0, 0), cell(1, 0)]);
    }

    #[test]
    fn camera_maps_the_sheet_onto_the_window() {
        let camera = Camera::new([1600., 900.]);
        for point in [[0., 0.], [800., 450.], [1600., 900.], [123., 700.]] {
            let eye = camera.eye_space(point);
            close(eye[2], -DISTANCE);
            let back = camera.project(eye).unwrap();
            close(back[0], point[0]);
            close(back[1], point[1]);
        }
        // The window's full height spans 40°.
        close(camera.eye_space([0., 0.])[1], DISTANCE * 20_f32.to_radians().tan());
        assert!(camera.project([0., 0., -NEAR * 0.5]).is_none());
    }

    #[test]
    fn pieces_rest_exactly_until_released_then_fly_into_the_eye() {
        let camera = Camera::new([1000., 800.]);
        let piece = Piece {
            rect: [300., 200., 10., 20.],
            source: [600., 400., 20., 40.],
            rank: 0.5,
            seed_at: [0.3, 0.4],
            sheet_uv: [0.3, 0.25],
        };
        let (corners, fade) = dust_corners(&camera, &piece, 0., 1.);
        close(fade, 1.);
        for (corner, at) in corners.iter().zip([[300., 200.], [310., 200.], [310., 220.], [300., 220.]]) {
            let p = camera.project(*corner).unwrap();
            close(p[0], at[0]);
            close(p[1], at[1]);
        }
        let rest = letter_vertices(&camera, &piece, clock(0.1, piece.rank), 1.);
        let front = camera.project(rest[0].eye).unwrap();
        close(front[0], 300.);
        close(front[1], 200.);
        // At rest only the front face is drawn.
        assert!(rest[4..].iter().all(|v| v.fade == 0.));
        // Two-thirds of the way, depth 1.5 · flight = 1: the ray has reached the eye.
        let late = letter_vertices(&camera, &piece, clock(1., piece.rank), 1.);
        assert_eq!(late[0].fade, 0.);
        let centre = plane(&camera, piece.rect).0;
        close(centre[2], -DISTANCE);
    }

    /// `letter_vertices` before one unit and one spin were shared per letter:
    /// three `eye_space` units, three `sin_cos` and two extra lengths.
    fn letter_vertices_reference(camera: &Camera, piece: &Piece, flight: f32, side: f32) -> [Vertex; 24] {
        let [x, y, w, h] = piece.rect;
        let origin = camera.eye_space([x, y]);
        let right = sub(camera.eye_space([x + w, y]), origin);
        let down = sub(camera.eye_space([x, y + h]), origin);
        let centre = add(origin, add(scale(right, 0.5), scale(down, 0.5)));
        let normal = normalize(cross(right, down));
        let hashed = piece.seed_at[0] * 127.1 + piece.seed_at[1] * 311.7;
        let random_a = chunk_random(hashed);
        let random_b = chunk_random(hashed + 19.17);
        let spin_axis = normalize([random_b[0] * 2. - 1. + 1e-5, random_b[1] * 2. - 1. + 1e-5, random_b[2] * 2. - 1. + 1e-5]);
        let seeds = [random_b[3], random_a[1], random_b[0]];
        let jitter = [random_b[0], random_b[1]];
        let depth = (-centre[2]).max(1e-5);
        let wd = wind(piece.sheet_uv, jitter);
        let d = travel(flight, [centre[0] / depth, -centre[1] / depth], wd, drift(piece.sheet_uv, jitter, wd), side);
        let shift = [d[0] * depth, -d[1] * depth, d[2] * depth];
        let angle = spin(flight, seeds);
        let fade = opacity(flight);
        let volume = smoothstep(0., 0.06, flight);
        let spun_normal = rotate(normal, spin_axis, angle);
        let spun_right = rotate(normalize(right), spin_axis, angle);
        let spun_down = rotate(normalize(down), spin_axis, angle);
        let (right_len, down_len) = (dot(right, right).sqrt(), dot(down, down).sqrt());
        let volume_depth = down_len * THICKNESS * volume;
        let corners: [(V3, V3); 8] = std::array::from_fn(|index| {
            let [u, v, z] = [index & 1, (index >> 1) & 1, index >> 2].map(|n| n as f32 - 0.5);
            let offset = add(scale(spun_right, right_len * u), scale(spun_down, down_len * v));
            let eye = add(add(centre, shift), add(offset, scale(spun_normal, volume_depth * z)));
            let ray = [
                dot(eye, spun_right) / right_len.max(1e-6),
                dot(eye, spun_down) / down_len.max(1e-6),
                dot(eye, spun_normal) / volume_depth.max(1e-6),
            ];
            (eye, ray)
        });
        let mut out = [Vertex::default(); 24];
        for (face, face_corners) in FACES.iter().enumerate() {
            for (k, &[u, v, z]) in face_corners.iter().enumerate() {
                let (eye, ray) = corners[u as usize + 2 * v as usize + 4 * z as usize];
                let [sx, sy, sw, sh] = piece.source;
                out[face * 4 + k] = Vertex {
                    eye,
                    fade: if volume_depth <= 1e-6 && face > 0 { 0. } else { fade },
                    uv: [sx + u * sw, sy + v * sh],
                    chunked: 1.,
                    volume_depth,
                    bounds: piece.source,
                    volume_point: [u, v, z],
                    face_index: face as f32,
                    volume_ray: ray,
                    _pad: 0.,
                };
            }
        }
        out
    }

    fn vertex_bits(v: &Vertex) -> Vec<u32> {
        let parts: [&[f32]; 9] =
            [&v.eye, &[v.fade], &v.uv, &[v.chunked, v.volume_depth], &v.bounds, &v.volume_point, &[v.face_index], &v.volume_ray, &[v._pad]];
        parts
            .concat()
            .into_iter()
            .map(f32::to_bits)
            .collect()
    }

    #[test]
    fn shared_unit_and_spin_leave_every_letter_vertex_bit_identical() {
        use graffitty_scene_core::{Pose, camera_motion::Frame, glam::Vec3, world_sheet};
        let flat = Camera::new([1170., 2532.]);
        // A world camera that moved and turned since the departure: the view path.
        let frame = |eye: Vec3, to: Vec3| Frame {
            transform: Pose::from_translation(eye).looking_to(to, Vec3::Y),
            rect: [-0.5, -0.5, 1., 1.],
        };
        let pieces = world_sheet::PieceCamera { focal: flat.focal(), distance: DISTANCE, viewport: flat.window };
        let view = world_sheet::FlightView::new(
            pieces,
            frame(Vec3::ZERO, Vec3::NEG_Z),
            [0., 0., 1170., 2532.],
            frame(Vec3::new(0.4, -0.2, 0.6), Vec3::new(0.1, 0., -1.)),
            [20., 40., 1100., 2400.],
            10.,
        );
        assert!(view.is_some(), "the test view is valid");
        let mut checked = 0;
        for camera in [flat, Camera { view, ..flat }, Camera::new([1., 1.])] {
            for i in 0..64 {
                let f = i as f32;
                let piece = Piece {
                    rect: [(f * 37.) % 1100., (f * 91.) % 2400., 6. + (i % 3) as f32 * 7., 14. + (i % 2) as f32 * 9.],
                    source: [f * 3., f * 5., 21., 42.],
                    rank: (f * 0.137) % 1.,
                    seed_at: [(f * 0.071) % 1., (f * 0.193) % 1.],
                    sheet_uv: [(f * 0.031) % 1., (f * 0.057) % 1.],
                };
                for flight in [0., 0.01, 0.06, 0.25, 0.5, 0.75, 1., 1.4] {
                    for side in [1., -1.] {
                        let got = letter_vertices(&camera, &piece, flight, side);
                        let want = letter_vertices_reference(&camera, &piece, flight, side);
                        for (k, (g, w)) in got.iter().zip(&want).enumerate() {
                            assert_eq!(vertex_bits(g), vertex_bits(w), "piece {i}, flight {flight}, side {side}, vertex {k}");
                        }
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 3 * 64 * 8 * 2);
    }

    #[test]
    fn a_shared_unit_maps_points_and_planes_bit_identically() {
        for camera in [Camera::new([1170., 2532.]), Camera::new([1600., 900.]), Camera::new([0., 0.])] {
            for point in [[0., 0.], [12.5, 700.25], [1169.9, 2531.9], [-40., 3000.]] {
                let a = camera.eye_space(point).map(f32::to_bits);
                let b = camera.eye_space_in(camera.unit(), point).map(f32::to_bits);
                assert_eq!(a, b, "{point:?}");
            }
            let rect = [300., 200., 10., 20.];
            let [x, y, w, h] = rect;
            let origin = camera.eye_space([x, y]);
            let right = sub(camera.eye_space([x + w, y]), origin);
            let down = sub(camera.eye_space([x, y + h]), origin);
            let want = (add(origin, add(scale(right, 0.5), scale(down, 0.5))), right, down);
            let got = plane(&camera, rect);
            assert_eq!([got.0, got.1, got.2].map(|v| v.map(f32::to_bits)), [want.0, want.1, want.2].map(|v| v.map(f32::to_bits)));
        }
    }

    /// Mirrors `scatter_chunks_smoke.gd`: eight letters split into [3, 3, 2],
    /// consecutive wide glyphs stay whole while same-row gaps and row changes
    /// split runs, reversed input stays safe without sorting, and every budget
    /// in [2, 3, 5, 8] preserves exact disjoint (x, y) glyph cell coverage.
    #[test]
    fn cell_runs_preserves_wide_glyphs_gaps_unsorted_order_and_exact_cells_across_budgets() {
        use std::collections::BTreeSet;

        let letters: Vec<Cell> = (0..8).map(|x| Cell::new(x, 0, 1)).collect();
        assert_eq!(
            cell_runs(&letters, 3),
            vec![Cell::new(0, 0, 3), Cell::new(3, 0, 3), Cell::new(6, 0, 2)],
        );

        let mixed = [
            Cell::new(0, 0, 2),
            Cell::new(2, 0, 2),
            Cell::new(4, 0, 1),
            Cell::new(7, 0, 1),
            Cell::new(0, 1, 1),
        ];
        assert_eq!(
            cell_runs(&mixed, 3),
            vec![
                Cell::new(0, 0, 4),
                Cell::new(4, 0, 1),
                Cell::new(7, 0, 1),
                Cell::new(0, 1, 1),
            ],
        );

        let mut reversed = letters.clone();
        reversed.reverse();
        assert_eq!(cell_runs(&reversed, 3), reversed);

        let expected: BTreeSet<(i32, i32)> = mixed
            .iter()
            .flat_map(|c| (c.column..c.column + c.span).map(move |x| (x, c.row)))
            .collect();
        for width in [2, 3, 5, 8] {
            let runs = cell_runs(&mixed, width);
            let mut covered = BTreeSet::new();
            for run in runs {
                assert!(run.span <= width + 1, "width {width}: {run:?}");
                for x in run.column..run.column + run.span {
                    assert!(
                        covered.insert((x, run.row)),
                        "width {width}: duplicate cell ({x}, {})",
                        run.row
                    );
                }
            }
            assert_eq!(covered, expected, "width {width}: exact glyph coverage");
        }
    }

    /// Mirrors `scatter_depth_smoke.gd` `release_ranks` checks: determinism &
    /// seed sensitivity, sampling without replacement, right-half-first 20%,
    /// mixed 2nd/3rd cohorts, offset/scale invariance, sparse right half,
    /// empty/single inputs, and vertical row spread across a 10×10 grid.
    #[test]
    fn release_ranks_invariants_match_scatter_depth_smoke() {
        let positions: Vec<f32> = (0..100).map(|i| (i % 10) as f32 / 9.).collect();
        let ranks = release_ranks(&positions, &mut Random::new(42), 1.);
        assert_eq!(ranks, release_ranks(&positions, &mut Random::new(42), 1.));
        assert_ne!(ranks, release_ranks(&positions, &mut Random::new(43), 1.));

        let mut ordered = ranks.clone();
        ordered.sort_by(f32::total_cmp);
        assert!(ordered.windows(2).all(|w| w[0] < w[1]), "sampling without replacement");

        let mut second = [0usize; 2];
        let mut final_group = [0usize; 2];
        for (i, &r) in ranks.iter().enumerate() {
            let right = usize::from(positions[i] >= 0.5);
            if r < 0.2 {
                assert_eq!(right, 1, "first 20% sampled only from right half");
            } else if r < 0.8 {
                second[right] += 1;
            } else {
                final_group[right] += 1;
            }
        }
        assert!(second[0] > 0 && second[1] > 0 && final_group[0] > 0 && final_group[1] > 0);

        let shifted: Vec<f32> = positions.iter().map(|&x| 10. + x * 20.).collect();
        assert_eq!(ranks, release_ranks(&shifted, &mut Random::new(42), 1.));

        let mut sparse = vec![0.0_f32; 100];
        sparse[99] = 1.0;
        let mut sparse_ranks = release_ranks(&sparse, &mut Random::new(42), 1.);
        assert!(sparse_ranks[99] < 0.2, "sparse right half releases first");
        sparse_ranks.sort_by(f32::total_cmp);
        assert_eq!(sparse_ranks, ordered);

        assert!(release_ranks(&[], &mut Random::new(42), 1.).is_empty());
        assert_eq!(release_ranks(&[0.3], &mut Random::new(42), 1.), vec![0.]);

        let mixed_rows = (0..10)
            .filter(|&row| {
                let early = (0..10).filter(|&col| ranks[row * 10 + col] < 0.2).count();
                early > 0 && early < 10
            })
            .count();
        assert!(mixed_rows >= 6, "first group spread vertically across {mixed_rows} of 10 rows");
    }

    #[test]
    fn flying_ratio_decreases_monotonically_and_honors_custom_endpoints() {
        let mut previous = 1.0_f32;
        for count in [0, 20, 60, 200, 600, 1200, 2400] {
            let ratio = flying_ratio(count, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT);
            assert!(
                ratio <= previous + 1e-6 && (0.1 - 1e-6..=0.5 + 1e-6).contains(&ratio),
                "count {count}: ratio {ratio} vs previous {previous}",
            );
            previous = ratio;
        }
        close(flying_ratio(20, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT), 0.5);
        close(flying_ratio(1200, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT), 0.1);
        close(flying_ratio(5000, SPARSE_RATIO, DENSE_RATIO, DENSE_COUNT), 0.1);
        close(flying_ratio(10, 0.8, 0.2, 400), 0.8);
        close(flying_ratio(400, 0.8, 0.2, 400), 0.2);
    }
}
