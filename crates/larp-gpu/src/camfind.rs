//! LOCAL VR EXPERIMENT (LARPCity-VR): finds where the scene's camera
//! reaches the card. Read-only. With `LARP_CAMFIND=<folder>`, a file named
//! `now` in that folder opens a one-second window. During it, every
//! constant buffer view bound to a draw or dispatch is searched for 4×4
//! matrices lined up with the game camera ([`set_camera`], the title's
//! camera writer in `apps/larp`). When the window closes, a report of what
//! was found (shader, slot, byte offset, kind, how often) is written to
//! `camfind-<n>.txt` in the folder.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// A 4×4 matrix, rows as stored.
pub type M4 = [[f32; 4]; 4];

/// The bytes of a view searched at most (from its start).
const SEARCH: u64 = 8192;
/// How long a window stays open.
const WINDOW_SECS: f32 = 1.0;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct State {
    camera: Option<M4>,
    opened: Option<Instant>,
    window: u32,
    camera_at_open: Option<M4>,
    scanned: HashSet<u64>,
    views: u64,
    /// The first bytes of one view per (shader, place) with a hit.
    dumps: Vec<(String, String, u64, Vec<u8>)>,
    hits: HashMap<Key, Found>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    shader: String,
    compute: bool,
    place: String,
    offset: u64,
    layout: Layout,
    kind: Kind,
}

struct Found {
    count: u64,
    address: u64,
    matrix: M4,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

fn folder() -> Option<&'static std::path::PathBuf> {
    static FOLDER: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| std::env::var_os("LARP_CAMFIND").filter(|v| !v.is_empty()).map(std::path::PathBuf::from))
        .as_ref()
}

/// Whether the finder or the GPU eye shift is asked for (`LARP_CAMFIND`
/// or `LARP_EYE_GPU_FILE` set): the camera writer hook feeds [`set_camera`].
pub fn enabled() -> bool {
    folder().is_some() || eye_file().is_some()
}

/// Whether a window is open: the draw code searches views only then.
#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// The game camera now (rows right, up, back, position), from the title's
/// camera writer, once per game tick. Also opens and closes windows.
pub fn set_camera(camera: M4) {
    let calls = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
    if calls % 15 == 1 {
        eye_poll();
    }
    // LOCAL VR EXPERIMENT: this tick's head turn (`crate::vr`).
    crate::vr::tick();
    let Some(folder) = folder() else { return };
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    s.camera = Some(camera);
    if let Some(opened) = s.opened {
        if opened.elapsed().as_secs_f32() >= WINDOW_SECS {
            ACTIVE.store(false, Ordering::Relaxed);
            s.opened = None;
            let report = report(&s);
            let path = folder.join(format!("camfind-{}.txt", s.window));
            s.hits.clear();
            s.scanned.clear();
            s.views = 0;
            s.dumps.clear();
            drop(s);
            let lines = report.lines().count();
            match std::fs::write(&path, report) {
                Ok(()) => tracing::warn!("VR EXPERIMENT: camera finder wrote {} ({lines} lines)", path.display()),
                Err(e) => tracing::warn!("VR EXPERIMENT: camera finder could not write {}: {e}", path.display()),
            }
        }
        return;
    }
    if calls % 15 == 0 && std::fs::remove_file(folder.join("now")).is_ok() {
        s.window += 1;
        s.opened = Some(Instant::now());
        s.camera_at_open = Some(camera);
        ACTIVE.store(true, Ordering::Relaxed);
        tracing::warn!("VR EXPERIMENT: camera finder window {} open", s.window);
    }
}

/// Searches the constant buffer view at title `address` of `len` bytes,
/// bound at `place` (root slot or table entry) of `shader`.
pub(crate) fn scan(address: u64, len: u64, shader: &str, place: &str, compute: bool) {
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    if !active() || !s.scanned.insert(address) {
        return;
    }
    let Some(camera) = s.camera else { return };
    s.views += 1;
    drop(s);
    let mut bytes = vec![0u8; len.min(SEARCH) as usize];
    if !crate::host::read_into(address as *const u8, &mut bytes) {
        return;
    }
    let mut found = Vec::new();
    let mut offset = 0usize;
    while offset + 64 <= bytes.len() {
        let mut stored = [[0f32; 4]; 4];
        for (k, f) in bytes[offset..offset + 64].chunks_exact(4).enumerate() {
            stored[k / 4][k % 4] = f32::from_le_bytes(f.try_into().expect("four bytes"));
        }
        for (layout, m) in [(Layout::Rows, stored), (Layout::Columns, transpose(&stored))] {
            if let Some(kind) = classify(&m, &camera) {
                found.push((offset as u64, layout, kind, stored));
            }
        }
        offset += 16;
    }
    // The camera's position as three floats, on any four bytes.
    let position = [camera[3][0], camera[3][1], camera[3][2]];
    let mut at = 0usize;
    while at + 12 <= bytes.len() {
        let v = |k: usize| f32::from_le_bytes(bytes[at + 4 * k..at + 4 * k + 4].try_into().expect("four bytes"));
        if (0..3).all(|k| (v(k) - position[k]).abs() <= 0.05) {
            let mut row = [[0f32; 4]; 4];
            row[0] = [v(0), v(1), v(2), if at + 16 <= bytes.len() { v(3) } else { 0.0 }];
            found.push((at as u64, Layout::Rows, Kind::Position, row));
        }
        at += 4;
    }
    if found.is_empty() {
        return;
    }
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    if s.dumps.len() < 24 && !s.dumps.iter().any(|d| d.0 == shader && d.1 == place) {
        let keep = bytes.len().min(2048);
        s.dumps.push((shader.to_owned(), place.to_owned(), address, bytes[..keep].to_vec()));
    }
    for (offset, layout, kind, matrix) in found {
        let key = Key { shader: shader.to_owned(), compute, place: place.to_owned(), offset, layout, kind };
        s.hits.entry(key).and_modify(|f| f.count += 1).or_insert(Found { count: 1, address, matrix });
    }
}

/// How the 16 floats are read: as stored (a row vector times the matrix,
/// `v·M`) or transposed (the matrix times a column vector).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Layout {
    Rows,
    Columns,
}

/// What a matrix lined up with the camera is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    /// World to view: the camera's position goes to the origin.
    View,
    /// World to clip: the camera's position goes to x = y = w = 0.
    ViewProjection,
    /// Columns along the camera's right and up, its translation not about
    /// the camera's position: camera-relative, another frame's, or another
    /// camera that looks the same way.
    Oriented,
    /// The camera itself (view to world): rows right, up, ±back, position.
    Camera,
    /// Three floats equal to the camera's position (within 5 cm).
    Position,
}

pub fn transpose(m: &M4) -> M4 {
    let mut t = [[0f32; 4]; 4];
    for (i, row) in m.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            t[j][i] = *v;
        }
    }
    t
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm3(a: [f32; 3]) -> f32 {
    dot3(a, a).sqrt()
}

/// |cos| of the angle between `a` and `b`; 0 for a null vector.
fn aligned(a: [f32; 3], b: [f32; 3]) -> f32 {
    let n = norm3(a) * norm3(b);
    if n < 1e-6 { 0.0 } else { (dot3(a, b) / n).abs() }
}

fn row3(r: [f32; 4]) -> [f32; 3] {
    [r[0], r[1], r[2]]
}

/// What `m` (read as `v·m`) is to `camera`, if it is lined up with it.
pub fn classify(m: &M4, camera: &M4) -> Option<Kind> {
    const COS: f32 = 0.999;
    if m.iter().flatten().any(|v| !v.is_finite() || v.abs() > 1e7) {
        return None;
    }
    let (right, up, back, position) = (row3(camera[0]), row3(camera[1]), row3(camera[2]), row3(camera[3]));
    // The camera itself: rows along right and up, the last its position.
    if aligned(row3(m[0]), right) > COS && aligned(row3(m[1]), up) > COS && aligned(row3(m[2]), back) > COS {
        let p = row3(m[3]);
        if (0..3).all(|j| (p[j] - position[j]).abs() <= 1e-3 * position[j].abs().max(1.0)) {
            return Some(Kind::Camera);
        }
    }
    let column = |j: usize| [m[0][j], m[1][j], m[2][j]];
    if aligned(column(0), right) < COS || aligned(column(1), up) < COS {
        return None;
    }
    // Where the camera's position goes, and how big the terms were.
    let mut out = [0f32; 4];
    let mut scale = [0f32; 4];
    for j in 0..4 {
        out[j] = position[0] * m[0][j] + position[1] * m[1][j] + position[2] * m[2][j] + m[3][j];
        scale[j] = (position[0] * m[0][j]).abs() + (position[1] * m[1][j]).abs() + (position[2] * m[2][j]).abs() + m[3][j].abs();
    }
    let zero = |j: usize| out[j].abs() <= 2e-6 * scale[j] + 1e-3;
    if zero(0) && zero(1) {
        if zero(2) && (out[3] - 1.0).abs() <= 1e-3 && m[0][3] == 0.0 && m[1][3] == 0.0 && m[2][3] == 0.0 {
            return Some(Kind::View);
        }
        if zero(3) && norm3(column(3)) > 1e-3 {
            return Some(Kind::ViewProjection);
        }
    }
    Some(Kind::Oriented)
}

fn report(s: &State) -> String {
    use std::fmt::Write;
    let mut r = String::new();
    let _ = writeln!(r, "camera finder window {} ({} constant views searched, {} distinct hits)", s.window, s.views, s.hits.len());
    if let Some(c) = s.camera_at_open {
        let _ = writeln!(r, "camera at open: right {:?} up {:?} back {:?} position {:?}", c[0], c[1], c[2], c[3]);
    }
    let _ = writeln!(r, "count\tkind\tlayout\tshader\tcompute\tplace\toffset\taddress\tmatrix (as stored, rows)");
    let mut hits: Vec<_> = s.hits.iter().collect();
    // The more telling kinds first, then the most frequent.
    let rank = |k: Kind| match k {
        Kind::View | Kind::ViewProjection | Kind::Position => 0,
        Kind::Camera => 1,
        Kind::Oriented => 2,
    };
    hits.sort_by(|a, b| rank(a.0.kind).cmp(&rank(b.0.kind)).then(b.1.count.cmp(&a.1.count)));
    for (k, f) in hits.into_iter().take(600) {
        let m = f.matrix;
        let _ = writeln!(
            r,
            "{}\t{:?}\t{:?}\t{}\t{}\t{}\t{:#x}\t{:#x}\t{:?} {:?} {:?} {:?}",
            f.count, k.kind, k.layout, k.shader, k.compute, k.place, k.offset, f.address, m[0], m[1], m[2], m[3]
        );
    }
    for (shader, place, address, bytes) in &s.dumps {
        let _ = writeln!(r, "
dump: shader {shader} at {place}, view {address:#x}, {} bytes (offset: four floats)", bytes.len());
        for (k, row) in bytes.chunks_exact(16).enumerate() {
            let f: Vec<f32> = row.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().expect("four bytes"))).collect();
            let _ = writeln!(r, "{:#05x}: {:?}", k * 16, f);
        }
    }
    r
}

// ---------------------------------------------------------------------------
// The eye shift on the card's per-view block.
//
// The title renders camera-relative: each frame it writes a 480-byte
// per-view block (view at +0x000, projection at +0x040, camera rotation at
// +0x080, minus the camera position at +0x0C0, the position about a tile
// at +0x0D0, view and projection again with a residual at +0x0E0/+0x120,
// view-projection at +0x160 and +0x1A0) that every world shader reads
// through its view table. With `LARP_EYE_GPU_FILE`, the file holds the
// shift in metres along the camera's right and how to apply it, read
// live: `0.032 m` puts it in the matrices' translation rows, `0.032 p` in
// the position vectors, `0` is off.

static EYE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static EYE_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(b'm');
static EYE_ON: AtomicBool = AtomicBool::new(false);
static EYE_SHIFTED: AtomicU64 = AtomicU64::new(0);
static EYE_SKIPPED_OTHER: AtomicU64 = AtomicU64::new(0);
static EYE_SKIPPED_OWNED: AtomicU64 = AtomicU64::new(0);

/// Whether a per-view block is the main camera's: a perspective projection
/// (+0x40, row vectors: [2][3] = +-1, [3][3] = 0) with a widescreen aspect
/// (y scale over x scale between 1.3 and 2.6) and a horizontal field of
/// view the player would use (50 to 140 degrees).
fn is_main_camera(bytes: &[u8]) -> bool {
    let p = |i: usize, j: usize| f(bytes, 0x40 + 16 * i + 4 * j);
    if (p(3, 3)).abs() > 1e-3 || (p(2, 3).abs() - 1.0).abs() > 1e-3 || p(0, 0) <= 0.0 || p(1, 1) <= 0.0 {
        return false;
    }
    let aspect = p(1, 1) / p(0, 0);
    let hfov = 2.0 * (1.0 / p(0, 0)).atan().to_degrees();
    (1.3..=2.6).contains(&aspect) && (50.0..=140.0).contains(&hfov)
}

fn eye_file() -> Option<&'static std::path::PathBuf> {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("LARP_EYE_GPU_FILE").filter(|v| !v.is_empty()).map(std::path::PathBuf::from))
        .as_ref()
}

/// Whether the eye shift is set (non-zero): the draw code looks at views then.
#[inline]
pub(crate) fn eye_active() -> bool {
    EYE_ON.load(Ordering::Relaxed) || crate::vr::look_on() || DUMPS_LEFT.load(Ordering::Relaxed) > 0 || ALT_ON.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// Leonida VR: alternating eyes (`alternate` in vr.txt). Each frame's main
// camera is moved half the eye distance to one side, the next frame's to
// the other: the left eye sees the even frames, the right eye the odd ones.
// The move is the position mode (`p`), which keeps the game's
// camera-relative drawing consistent (13 December dumps). The block's
// second view set is the frame before's camera, here the other eye's, so
// its translation gets the eyes' distance as well (times `mv`, to try the
// sign), or the upscaler would see no motion between the eyes.
//
// A frame is known by its camera (rotation and the upscaler's jitter,
// which changes every frame): the first block of a new camera takes the
// other eye from the last. The upscaler's dispatch then finds its frame's
// eye by its jitter ([`eye_for_jitter`]).

static ALT_ON: AtomicBool = AtomicBool::new(false);
static ALT_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static ALT_MV_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Recent frames: camera signature, the projection's jitter terms, eye (0 left, 1 right).
static ALT_FRAMES: Mutex<Vec<(u64, [f32; 2], u8)>> = Mutex::new(Vec::new());
static ALT_FRAMES_SEEN: AtomicU64 = AtomicU64::new(0);
static ALT_UNJITTERED: AtomicU64 = AtomicU64::new(0);
static ALT_SHIFT_UNJITTERED: AtomicBool = AtomicBool::new(true);

/// How many camera blocks without jitter were left alone.
pub(crate) fn alternate_unjittered() -> u64 {
    ALT_UNJITTERED.load(Ordering::Relaxed)
}

static EYE_HISTORY_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `eyehistory` in vr.txt: 0 off (one upscaler history for both eyes), else
/// a history per eye with the motion vectors times this (a history per eye
/// is two game frames old, the vectors one).
pub(crate) fn set_eye_history(text: &str) {
    let v = text.split_whitespace().next().and_then(|w| w.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 4.0);
    EYE_HISTORY_BITS.store(v.to_bits(), Ordering::Relaxed);
    tracing::warn!("VR EXPERIMENT: upscaler history per eye {}", if v > 0.0 { format!("on, motion vectors x{v}") } else { "off".into() });
}

/// The motion vectors' factor when alternating eyes keep a history per eye.
pub(crate) fn eye_history() -> Option<f32> {
    let v = f32::from_bits(EYE_HISTORY_BITS.load(Ordering::Relaxed));
    (v > 0.0 && alternate_on()).then_some(v)
}

/// Half the eye distance alternating eyes moves the camera by (metres).
pub(crate) fn alternate_half() -> f32 {
    f32::from_bits(ALT_BITS.load(Ordering::Relaxed))
}

/// Whether alternating eyes is on.
pub(crate) fn alternate_on() -> bool {
    ALT_ON.load(Ordering::Relaxed)
}

/// `"<metres> [mv] [unjittered]"`: half the eye distance (0 off, clamped to
/// 0.1 m), the motion correction's factor (default 1), and 0 to leave the
/// unjittered camera copies at the centre (default: moved with the frame).
pub(crate) fn set_alternate(text: &str) {
    let mut words = text.split_whitespace();
    let metres = words.next().and_then(|w| w.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 0.1);
    let mv = words.next().and_then(|w| w.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(1.0).clamp(-2.0, 2.0);
    ALT_BITS.store(metres.to_bits(), Ordering::Relaxed);
    ALT_MV_BITS.store(mv.to_bits(), Ordering::Relaxed);
    let unjittered = words.next().is_none_or(|w| w != "0");
    ALT_SHIFT_UNJITTERED.store(unjittered, Ordering::Relaxed);
    ALT_ON.store(metres > 0.0, Ordering::Relaxed);
    tracing::warn!(
        "VR EXPERIMENT: alternating eyes now {metres} m to each side, motion correction x{mv} (0 is off), unjittered camera copies {}",
        if unjittered { "moved with the frame's eye" } else { "left at the centre" }
    );
}

/// The eye of the frame a block belongs to, assigning one to a new frame.
fn alt_eye(bytes: &[u8]) -> u8 {
    // Only the upscaler's jitter: the same in every main-camera block of a
    // frame, new each frame. The rotation is not used: the head-look turn
    // changes it part way through a frame (13 December log: about two
    // signatures per frame, so one frame's blocks were split between the
    // eyes). The jitter sequence repeats after some frames, so only the
    // newest few frames are looked at.
    let sig = bytes[0x60..0x68].iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| (h ^ u64::from(x)).wrapping_mul(0x100_0000_01b3));
    let mut frames = ALT_FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, _, eye)) = frames.iter().rev().take(3).find(|(s, _, _)| *s == sig) {
        return eye;
    }
    let eye = frames.last().map_or(0, |&(_, _, e)| 1 - e);
    frames.push((sig, [f(bytes, 0x60), f(bytes, 0x64)], eye));
    let n = frames.len();
    if n > 32 {
        frames.drain(..n - 32);
    }
    ALT_FRAMES_SEEN.fetch_add(1, Ordering::Relaxed);
    eye
}

/// The eye of the frame whose upscaler jitter (render pixels) is `jitter`.
pub(crate) fn eye_for_jitter(jitter: [f32; 2], render: [u32; 2]) -> Option<u8> {
    let frames = ALT_FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    let want = [jitter[0].abs(), jitter[1].abs()];
    let w = [render[0].max(1) as f32 / 2.0, render[1].max(1) as f32 / 2.0];
    frames
        .iter()
        .rev()
        .take(6)
        .find(|(_, j, _)| (j[0].abs() * w[0] - want[0]).abs() < 0.03 && (j[1].abs() * w[1] - want[1]).abs() < 0.03)
        .map(|&(_, _, e)| e)
}

/// The newest frames' jitter in render pixels (for the log).
pub(crate) fn recent_jitters(render: [u32; 2]) -> Vec<[f32; 2]> {
    let frames = ALT_FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    let w = [render[0].max(1) as f32 / 2.0, render[1].max(1) as f32 / 2.0];
    frames.iter().rev().take(4).map(|(_, j, _)| [j[0] * w[0], j[1] * w[1]]).collect()
}

/// How many frames have been given an eye so far.
pub(crate) fn alternate_frames() -> u64 {
    ALT_FRAMES_SEEN.load(Ordering::Relaxed)
}

/// Leonida VR: main-camera blocks still to write to the log in full
/// (`camdump` in vr.txt), each as 30 rows of four numbers.
static DUMPS_LEFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DUMP_LAST: Mutex<Option<(u64, Instant)>> = Mutex::new(None);

/// From the settings thread: write the next main-camera blocks to the log.
pub(crate) fn arm_dump() {
    DUMPS_LEFT.store(8, Ordering::Release);
    tracing::warn!("VR EXPERIMENT: camera dump armed: the next 8 main-camera blocks, about 40 ms apart");
}

fn dump_block(address: u64, bytes: &[u8]) {
    if DUMPS_LEFT.load(Ordering::Relaxed) == 0 {
        return;
    }
    {
        let mut last = DUMP_LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|(_, t)| t.elapsed().as_millis() < 40) {
            return;
        }
        *last = Some((address, Instant::now()));
    }
    let left = DUMPS_LEFT.fetch_sub(1, Ordering::AcqRel).saturating_sub(1);
    let mut text = String::new();
    for row in 0..30 {
        let at = row * 16;
        text.push_str(&format!(
            "\n  +{at:03x}: {:>12.5} {:>12.5} {:>12.5} {:>12.5}",
            f(bytes, at),
            f(bytes, at + 4),
            f(bytes, at + 8),
            f(bytes, at + 12)
        ));
    }
    tracing::warn!("VR CAMDUMP {address:#x} ({left} left){text}");
}

/// `"<metres> [m|p]"`: the shift (clamped to ±0.5 m; anything else 0) and the mode.
pub fn parse_eye(text: &str) -> (f32, u8) {
    let mut words = text.split_whitespace();
    let metres = words.next().and_then(|w| w.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-0.5, 0.5);
    let mode = match words.next().map(|w| w.to_ascii_lowercase()) {
        Some(w) if w.starts_with('p') => b'p',
        Some(w) if w.starts_with('b') => b'b',
        Some(w) if w.starts_with('r') => b'r',
        _ => b'm',
    };
    (metres, mode)
}

/// Leonida VR: the shift from `vr.txt` (`eye = 0.032`, `eye = 0.032 p`,
/// `eye = 0` off), the same text as the file's.
pub(crate) fn set_eye(text: &str) {
    let (metres, mode) = parse_eye(text);
    EYE_BITS.store(metres.to_bits(), Ordering::Relaxed);
    EYE_MODE.store(mode, Ordering::Relaxed);
    EYE_ON.store(metres != 0.0, Ordering::Relaxed);
    tracing::warn!(
        "VR EXPERIMENT: GPU eye shift now {metres} m, mode {} ({} blocks shifted so far)",
        mode as char,
        EYE_SHIFTED.load(Ordering::Relaxed)
    );
}

/// Re-reads the file (from [`set_camera`], every 15 game ticks).
fn eye_poll() {
    let Some(path) = eye_file() else { return };
    let (metres, mode) = std::fs::read_to_string(path).map(|t| parse_eye(&t)).unwrap_or((0.0, b'm'));
    let old = (f32::from_bits(EYE_BITS.load(Ordering::Relaxed)), EYE_MODE.load(Ordering::Relaxed));
    if (metres, mode) != old {
        EYE_BITS.store(metres.to_bits(), Ordering::Relaxed);
        EYE_MODE.store(mode, Ordering::Relaxed);
        EYE_ON.store(metres != 0.0, Ordering::Relaxed);
        tracing::warn!(
            "VR EXPERIMENT: GPU eye shift now {metres} m, mode {} ({} blocks shifted so far)",
            mode as char,
            EYE_SHIFTED.load(Ordering::Relaxed)
        );
    }
}

fn f(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn put(bytes: &mut [u8], at: usize, v: f32) {
    bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// Whether `bytes` (480 or more) is an unshifted per-view block: view and
/// camera rotation transposes of each other, both with translation rows
/// exactly (0, 0, 0, 1), a unit right row, and a position row ending in 1.
pub fn is_view_block(bytes: &[u8]) -> bool {
    if bytes.len() < 0x1E0 {
        return false;
    }
    let row_is = |at: usize, v: [f32; 4]| (0..4).all(|k| f(bytes, at + 4 * k) == v[k]);
    if !row_is(0x30, [0.0, 0.0, 0.0, 1.0]) || !row_is(0xB0, [0.0, 0.0, 0.0, 1.0]) || f(bytes, 0xCC) != 1.0 {
        return false;
    }
    let right = [f(bytes, 0x80), f(bytes, 0x84), f(bytes, 0x88)];
    if (dot3(right, right) - 1.0).abs() > 1e-3 {
        return false;
    }
    // view[i][j] == camera[j][i] for the 3×3.
    (0..3).all(|i| (0..3).all(|j| (f(bytes, 16 * i + 4 * j) - f(bytes, 0x80 + 16 * j + 4 * i)).abs() < 1e-5))
        && (0..16).all(|k| f(bytes, 4 * k).is_finite() && f(bytes, 0x160 + 4 * k).is_finite())
}

/// Moves the eye of a per-view block `metres` along its camera's right.
/// `b'm'`: the translation rows of the view (+0x030, +0x110) and of the
/// view-projections (+0x190, +0x1D0, through the projection's first row).
/// `b'p'`: the position vectors (+0x0C0 holds minus the position, +0x0D0
/// the position about its tile).
pub fn shift_block(bytes: &mut [u8], metres: f32, mode: u8) {
    let d = metres;
    // Leonida VR (13 December): `b'r'` moves only the second view's
    // translation row (+0x110) and its view-projection (+0x1D0), the set
    // with the residual; `b'b'` does that and the position vectors (`p`).
    // In `p` the world moved but car wheels did not: they look drawn
    // through the second set.
    if mode == b'r' || mode == b'b' {
        put(bytes, 0x110, f(bytes, 0x110) - d);
        for j in 0..4 {
            put(bytes, 0x1D0 + 4 * j, f(bytes, 0x1D0 + 4 * j) - d * f(bytes, 0x120 + 4 * j));
        }
        if mode == b'r' {
            return;
        }
    }
    if mode == b'p' || mode == b'b' {
        for j in 0..3 {
            let r = f(bytes, 0x80 + 4 * j);
            put(bytes, 0xC0 + 4 * j, f(bytes, 0xC0 + 4 * j) - d * r);
            put(bytes, 0xD0 + 4 * j, f(bytes, 0xD0 + 4 * j) + d * r);
        }
        return;
    }
    // A point at view x lands at x - d: the view's translation row gains
    // (-d, 0, 0); the view-projection's gains (-d) times projection row 0.
    put(bytes, 0x30, -d);
    put(bytes, 0x110, f(bytes, 0x110) - d);
    for j in 0..4 {
        put(bytes, 0x190 + 4 * j, f(bytes, 0x190 + 4 * j) - d * f(bytes, 0x40 + 4 * j));
        put(bytes, 0x1D0 + 4 * j, f(bytes, 0x1D0 + 4 * j) - d * f(bytes, 0x120 + 4 * j));
    }
}

type M4f = [[f32; 4]; 4];

fn read4(bytes: &[u8], at: usize) -> M4f {
    let mut m = [[0.0; 4]; 4];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = f(bytes, at + 16 * i + 4 * j);
        }
    }
    m
}

fn write4(bytes: &mut [u8], at: usize, m: &M4f) {
    for (i, row) in m.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            put(bytes, at + 16 * i + 4 * j, *v);
        }
    }
}

fn mul4(a: &M4f, b: &M4f) -> M4f {
    let mut m = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            m[i][j] = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

/// The inverse of a rigid row-vector matrix `[R 0; t 1]`: `[R^T 0; -t R^T 1]`.
fn rigid_inverse(m: &M4f) -> M4f {
    let mut r = [[0.0; 4]; 4];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = m[j][i];
        }
    }
    for j in 0..3 {
        r[3][j] = -(0..3).map(|k| m[3][k] * m[j][k]).sum::<f32>();
    }
    r[3][3] = 1.0;
    r
}

/// Turns the camera of a per-view block by `turn` (rows: the head's right,
/// up and back in the camera's axes; `crate::vr::turn_matrix`) and then
/// moves the eye `metres` along the turned right. In view space that is
/// `N = [turn^T 0; (-metres, 0, 0) 1]`: each view `V` becomes `V N`, each
/// view-projection `VP` (kept as the game made it, jitter and all) becomes
/// `V N V^-1 VP`, and the camera rotation becomes `turn C`. With no turn it
/// is the same as [`shift_block`]'s matrix mode.
pub fn look_block(bytes: &mut [u8], turn: &[[f32; 3]; 3], metres: f32) {
    let mut n = [[0.0; 4]; 4];
    for i in 0..3 {
        for j in 0..3 {
            n[i][j] = turn[j][i];
        }
    }
    n[3] = [-metres, 0.0, 0.0, 1.0];
    for (view, vp) in [(0x000, 0x160), (0x0E0, 0x1A0)] {
        let v = read4(bytes, view);
        let turned = mul4(&v, &n);
        let to_vp = mul4(&mul4(&turned, &rigid_inverse(&v)), &read4(bytes, vp));
        write4(bytes, view, &turned);
        write4(bytes, vp, &to_vp);
    }
    let c = read4(bytes, 0x80);
    for i in 0..3 {
        for j in 0..3 {
            put(bytes, 0x80 + 16 * i + 4 * j, (0..3).map(|k| turn[i][k] * c[k][j]).sum());
        }
    }
}

/// Whether `len` bytes from `address` are committed, writable memory.
fn writable(address: u64, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, PAGE_WRITECOMBINE, VirtualQuery,
    };
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a query of any address; `info` is ours.
    let got = unsafe { VirtualQuery(address as *const _, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    if got == 0 || info.State != MEM_COMMIT {
        return false;
    }
    let protect = info.Protect & !PAGE_WRITECOMBINE;
    let end = info.BaseAddress as usize + info.RegionSize;
    (protect == PAGE_READWRITE || protect == PAGE_EXECUTE_READWRITE) && address as usize + len <= end
}

/// For a constant view a draw binds: a per-view block is shifted in place
/// in title memory, before the runner copies it for the card.
pub(crate) fn eye_view(address: u64, size: u64) {
    if size < 0x1E0 {
        return;
    }
    // Leonida VR: a block the card owns is not read (its title bytes are
    // stale) and not moved: the move would not reach the card.
    if crate::regions::touches_taken(address as usize, 0x1E0) {
        EYE_SKIPPED_OWNED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let mut bytes = [0u8; 0x1E0];
    if !crate::host::read_into(address as *const u8, &mut bytes) || !is_view_block(&bytes) {
        return;
    }
    // Only the main camera moves (13 December: moving every view block also
    // moved the shadow, light and reflection cameras, whose results are then
    // applied with matrices that were not moved: black patches, broken
    // wheels). The main camera is a widescreen perspective; the others are
    // orthographic (sun), square (lights, cube faces) or far narrower.
    if !is_main_camera(&bytes) {
        EYE_SKIPPED_OTHER.fetch_add(1, Ordering::Relaxed);
        return;
    }
    dump_block(address, &bytes);
    // A block shifted already holds what was written (the position mode
    // leaves it a view block): the hash of what was last written there.
    static WRITTEN: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    let hash = |b: &[u8]| b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &x| (h ^ u64::from(x)).wrapping_mul(0x100_0000_01b3));
    let written = WRITTEN.get_or_init(Default::default);
    if written.lock().unwrap_or_else(|e| e.into_inner()).get(&address) == Some(&hash(&bytes)) {
        return;
    }
    if ALT_ON.load(Ordering::Relaxed) {
        crate::vr::note_xscale(f(&bytes, 0x40));
        // A main-camera-shaped block without the upscaler's jitter is not the
        // frame's camera (13 December log: such blocks counted as frames of
        // their own and flipped the eye mid-frame, so the left eye got about
        // half again as many frames as the right). Left alone.
        // They are still drawn into the frame, though (13 December: the
        // phone glitched with them left at the centre while the world moved
        // to one eye), so by default they take the eye of the frame being
        // drawn, without counting as a frame of their own.
        let eye = if f(&bytes, 0x60) == 0.0 && f(&bytes, 0x64) == 0.0 {
            ALT_UNJITTERED.fetch_add(1, Ordering::Relaxed);
            if !ALT_SHIFT_UNJITTERED.load(Ordering::Relaxed) {
                return;
            }
            match ALT_FRAMES.lock().unwrap_or_else(|e| e.into_inner()).last() {
                Some(&(_, _, e)) => e,
                None => return,
            }
        } else {
            alt_eye(&bytes)
        };
        if !writable(address, bytes.len()) {
            return;
        }
        let d = f32::from_bits(ALT_BITS.load(Ordering::Relaxed));
        let s = if eye == 0 { -1.0 } else { 1.0 };
        shift_block(&mut bytes, s * d, b'p');
        let mv = f32::from_bits(ALT_MV_BITS.load(Ordering::Relaxed));
        if mv != 0.0 {
            shift_block(&mut bytes, mv * 2.0 * s * d, b'r');
        }
        // SAFETY: committed read-write memory (checked), the title's block.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), address as *mut u8, bytes.len()) };
        let mut w = written.lock().unwrap_or_else(|e| e.into_inner());
        if w.len() > 4096 {
            w.clear();
        }
        w.insert(address, hash(&bytes));
        return;
    }
    let metres = f32::from_bits(EYE_BITS.load(Ordering::Relaxed));
    let mode = EYE_MODE.load(Ordering::Relaxed);
    crate::vr::note_xscale(f(&bytes, 0x40));
    // LOCAL VR EXPERIMENT: the head's turn (`crate::vr`), with the matrix mode.
    let turn = if mode == b'm' { crate::vr::look_now() } else { None };
    if (metres == 0.0 && turn.is_none()) || !writable(address, bytes.len()) {
        return;
    }
    match turn {
        Some(turn) => look_block(&mut bytes, &turn, metres),
        None => shift_block(&mut bytes, metres, mode),
    }
    // SAFETY: committed read-write memory (checked), the title's block.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), address as *mut u8, bytes.len()) };
    {
        let mut w = written.lock().unwrap_or_else(|e| e.into_inner());
        if w.len() > 4096 {
            w.clear();
        }
        w.insert(address, hash(&bytes));
    }
    let n = EYE_SHIFTED.fetch_add(1, Ordering::Relaxed) + 1;
    if n == 1 || n % 2000 == 0 {
        tracing::warn!(
            "VR EXPERIMENT: GPU eye shift: {n} main-camera blocks shifted (last {address:#x}); left alone: {} other cameras, {} in card-owned memory",
            EYE_SKIPPED_OTHER.load(Ordering::Relaxed),
            EYE_SKIPPED_OWNED.load(Ordering::Relaxed)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera at (1200, -800, 40) turned 30° about z, rows right, up, back, position.
    fn camera() -> M4 {
        let (s, c) = 30f32.to_radians().sin_cos();
        // right, forward (as "up" in a z-up world the engine calls up the
        // view's up: here z), back = -forward.
        [[c, s, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [s, -c, 0.0, 0.0], [1200.0, -800.0, 40.0, 1.0]]
    }

    fn mul(a: &M4, b: &M4) -> M4 {
        let mut m = [[0f32; 4]; 4];
        for i in 0..4 {
            for j in 0..4 {
                m[i][j] = (0..4).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        m
    }

    /// The inverse of a rigid camera: world to view.
    fn view(c: &M4) -> M4 {
        let mut v = [[0f32; 4]; 4];
        for i in 0..3 {
            for j in 0..3 {
                v[i][j] = c[j][i];
            }
        }
        for j in 0..3 {
            v[3][j] = -(0..3).map(|k| c[3][k] * c[j][k]).sum::<f32>();
        }
        v[3][3] = 1.0;
        v
    }

    /// A right-handed perspective (looking down -z), row-vector form.
    fn projection() -> M4 {
        let (f, a, n, far) = (1.0 / 0.5f32.tan(), 16.0 / 9.0, 0.05f32, 10_000f32);
        [[f / a, 0.0, 0.0, 0.0], [0.0, f, 0.0, 0.0], [0.0, 0.0, n / (far - n), -1.0], [0.0, 0.0, far * n / (far - n), 0.0]]
    }

    #[test]
    fn finds_view_view_projection_and_camera() {
        let c = camera();
        let v = view(&c);
        assert_eq!(classify(&v, &c), Some(Kind::View));
        assert_eq!(classify(&mul(&v, &projection()), &c), Some(Kind::ViewProjection));
        assert_eq!(classify(&c, &c), Some(Kind::Camera));
    }

    /// A per-view block as the title writes it, for `camera()`.
    fn block() -> Vec<u8> {
        let c = camera();
        let mut v = view(&c);
        v[3] = [0.0, 0.0, 0.0, 1.0];
        let p = projection();
        let vp = mul(&v, &p);
        let mut rot = c;
        rot[3] = [0.0, 0.0, 0.0, 1.0];
        let mut b = vec![0u8; 0x1E0];
        let mut put_m = |at: usize, m: &M4| {
            for (k, x) in m.iter().flatten().enumerate() {
                b[at + 4 * k..at + 4 * k + 4].copy_from_slice(&x.to_le_bytes());
            }
        };
        put_m(0x000, &v);
        put_m(0x040, &p);
        put_m(0x080, &rot);
        put_m(0x0E0, &v);
        put_m(0x120, &p);
        put_m(0x160, &vp);
        put_m(0x1A0, &vp);
        let mut row = |at: usize, r: [f32; 4]| {
            for (k, x) in r.iter().enumerate() {
                b[at + 4 * k..at + 4 * k + 4].copy_from_slice(&x.to_le_bytes());
            }
        };
        row(0xC0, [-c[3][0], -c[3][1], -c[3][2], 1.0]);
        row(0xD0, [c[3][0] - 1280.0, c[3][1] + 768.0, c[3][2], 0.0]);
        b
    }

    fn matrix(b: &[u8], at: usize) -> M4 {
        let mut m = [[0f32; 4]; 4];
        for k in 0..16 {
            m[k / 4][k % 4] = f(b, at + 4 * k);
        }
        m
    }

    #[test]
    fn eye_shift_in_the_matrices_is_a_camera_moved_right() {
        let mut b = block();
        assert!(is_view_block(&b));
        shift_block(&mut b, 0.032, b'm');
        assert!(!is_view_block(&b), "a shifted block is not shifted again");
        // The camera moved 3.2 cm right, rendered camera-relative to the old position.
        let c = camera();
        let mut eye = c;
        for j in 0..3 {
            eye[3][j] += 0.032 * c[0][j];
        }
        // A world point, camera-relative to the old position.
        let world = [1210.0f32, -790.0, 41.0];
        let q = [world[0] - c[3][0], world[1] - c[3][1], world[2] - c[3][2], 1.0];
        let apply = |m: &M4, v: [f32; 4]| -> [f32; 4] {
            let mut o = [0f32; 4];
            for j in 0..4 {
                o[j] = (0..4).map(|i| v[i] * m[i][j]).sum();
            }
            o
        };
        let want = apply(&mul(&view(&eye), &projection()), [world[0], world[1], world[2], 1.0]);
        for at in [0x160, 0x1A0] {
            let got = apply(&matrix(&b, at), q);
            assert!((0..4).all(|j| (got[j] - want[j]).abs() < 1e-3), "{at:#x}: {got:?} vs {want:?}");
        }
        let got = apply(&matrix(&b, 0), q);
        let want = apply(&view(&eye), [world[0], world[1], world[2], 1.0]);
        assert!((0..4).all(|j| (got[j] - want[j]).abs() < 1e-3));
    }

    #[test]
    fn eye_shift_in_the_positions_moves_them_along_right() {
        let mut b = block();
        let before = b.clone();
        shift_block(&mut b, -0.032, b'p');
        let (s, c) = 30f32.to_radians().sin_cos();
        assert!((f(&b, 0xC0) - (f(&before, 0xC0) + 0.032 * c)).abs() < 1e-4);
        assert!((f(&b, 0xD4) - (f(&before, 0xD4) - 0.032 * s)).abs() < 1e-4);
        assert_eq!(&b[..0xC0], &before[..0xC0]);
        assert_eq!(&b[0xE0..], &before[0xE0..]);
    }

    #[test]
    fn look_with_no_turn_is_the_eye_shift() {
        let mut a = block();
        let mut b = block();
        shift_block(&mut a, 0.032, b'm');
        look_block(&mut b, &crate::vr::IDENTITY, 0.032);
        for k in 0..0x1E0 / 4 {
            let (x, y) = (f(&a, 4 * k), f(&b, 4 * k));
            assert!((x - y).abs() < 1e-3 * x.abs().max(1.0), "float {k}: {x} vs {y}");
        }
    }

    #[test]
    fn a_turned_block_is_the_turned_camera() {
        let mut b = block();
        let turn = crate::vr::turn_matrix([0.4, -0.2, 0.05]);
        look_block(&mut b, &turn, 0.0);
        // Still a view block (view and camera transposes, zero translations).
        assert!(is_view_block(&b));
        // The camera rotation is turn C.
        let c = camera();
        let got = matrix(&b, 0x80);
        for i in 0..3 {
            for j in 0..3 {
                let want: f32 = (0..3).map(|k| turn[i][k] * c[k][j]).sum();
                assert!((got[i][j] - want).abs() < 1e-5);
            }
        }
        // The view-projection is the new view times the projection.
        let vp = mul(&matrix(&b, 0x000), &projection());
        let got = matrix(&b, 0x160);
        for i in 0..4 {
            for j in 0..4 {
                assert!((got[i][j] - vp[i][j]).abs() < 1e-3 * vp[i][j].abs().max(1.0), "{i},{j}: {} vs {}", got[i][j], vp[i][j]);
            }
        }
    }

    #[test]
    fn a_turned_eye_shift_moves_along_the_turned_right() {
        let mut b = block();
        let turn = crate::vr::turn_matrix([std::f32::consts::FRAC_PI_2, 0.0, 0.0]);
        look_block(&mut b, &turn, 0.1);
        // A point at the new camera's right, 0.1 m out, is at view x = 0.
        let c = matrix(&b, 0x80);
        let v = matrix(&b, 0x000);
        let p = [0.1 * c[0][0], 0.1 * c[0][1], 0.1 * c[0][2], 1.0];
        let x: f32 = (0..4).map(|k| p[k] * v[k][0]).sum();
        assert!(x.abs() < 1e-5, "{x}");
    }

    #[test]
    fn parses_the_eye_file() {
        assert_eq!(parse_eye("0.032 m"), (0.032, b'm'));
        assert_eq!(parse_eye("-0.25 p\r\n"), (-0.25, b'p'));
        assert_eq!(parse_eye("2"), (0.5, b'm'));
        assert_eq!(parse_eye("junk"), (0.0, b'm'));
        assert_eq!(parse_eye(""), (0.0, b'm'));
    }

    #[test]
    fn camera_relative_is_oriented() {
        let c = camera();
        let mut relative = c;
        relative[3] = [0.0, 0.0, 0.0, 1.0];
        let vp = mul(&view(&relative), &projection());
        assert_eq!(classify(&vp, &c), Some(Kind::Oriented));
    }

    #[test]
    fn ignores_identity_zeros_and_other_directions() {
        let c = camera();
        let identity = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        assert_eq!(classify(&identity, &c), None);
        assert_eq!(classify(&[[0.0; 4]; 4], &c), None);
        let mut nan = view(&c);
        nan[1][1] = f32::NAN;
        assert_eq!(classify(&nan, &c), None);
    }

    #[test]
    fn a_shifted_eye_is_still_view_projection_of_the_shifted_camera_only() {
        let c = camera();
        let mut eye = c;
        for j in 0..3 {
            eye[3][j] += 0.032 * c[0][j];
        }
        let vp = mul(&view(&eye), &projection());
        assert_eq!(classify(&vp, &eye), Some(Kind::ViewProjection));
        assert_eq!(classify(&vp, &c), Some(Kind::Oriented));
    }
}
