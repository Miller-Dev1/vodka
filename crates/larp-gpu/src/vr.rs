//! LOCAL VR EXPERIMENT: the game picture in an OpenXR headset (Phase 4).
//!
//! Off unless `LARP_VR_FILE` names a settings file. That file is read live
//! (about twice a second), so one install covers a whole test session:
//!
//! ```text
//! vr = on              # off: no headset session at all
//! screen = room        # room: a screen fixed in the room; head: locked to
//!                      # the head; frame: placed where the frame's camera
//!                      # looked (follows the head without lag)
//! distance = 2.5       # metres to the screen
//! width = auto         # metres, `fit` (the game's field of view), or auto
//!                      # (3 m in a room, fit otherwise)
//! height = 0           # metres up (+) or down (-)
//! look = off             # game (or on): the head turns the game's own camera
//!                        # through its look input; block: turns the per-view
//!                        # block only (glitches: sky, TAA, culling)
//! yaw = 1                # look scales (1 = one to one, 0 = locked)
//! pitch = 1
//! roll = 0               # block look only
//! recenter = 0           # change the value to recentre
//! view = picture         # depth: show the distance the pass reads (checking)
//! dump = 0               # change the value to save the headset picture and
//!                        # the depth beside this file (to check stereo)
//! map = 0                # change the value to write one frame's map of the
//!                        # title's submissions to the log (`crate::vrmap`)
//! eye = 0                # move the game's camera this many metres to the
//!                        # right (negative: left) on the card, 0 off
//! alternate = 0          # true 3D: half the eye distance in metres (0.032),
//!                        # optionally a motion factor after it; 0 off.
//!                        # Needs stereo = 1 and colour = on
//! replay = 0             # change the value to run one frame's world a second
//!                        # time, unchanged (`crate::vrreplay`; can crash)
//! srgb = on              # the headset image's format (off: linear)
//! colour = on            # draw the picture with the colour controls below
//!                        # (off: a plain copy at full size)
//! brightness = 0         # added, -0.5 to 0.5
//! contrast = 1           # about mid grey
//! saturation = 1         # 0 grey, 1 as is
//! gamma = 1              # above 1 darker mid tones
//! scale = 0.5            # headset image size against the game's picture
//! stereo = off           # on: two eyes from the frame's depth (swap: eyes
//!                        # swapped, to check); needs colour = on
//! ipd = 0.064            # metres between the eyes
//! depth = 1              # stereo strength (1 = true scale)
//! hud = flat             # flat: the HUD stays on the screen plane; warp
//! method = fast          # fast: smoothed depth, a few taps (edges stretch);
//!                        # search: exact edges, slower, can sparkle
//! steps = 16             # depth search steps per pixel (search)
//! closest = 0.5          # metres: nothing is taken as nearer than this
//! ```
//!
//! The picture is copied at each present into one of three textures of
//! ours (`record_copy`, `presented`). A thread of its own runs the OpenXR
//! session (`xr/xrbridge.c`) on the game's device, with a queue of its own,
//! waiting for the game's graphics fence before it copies the newest
//! picture into the swapchain and shows it as one quad layer. With `look`
//! on, the head's rotation goes into each per-view block through
//! `crate::camfind` (`look_now`). Any failure (no loader, no runtime, no
//! headset) is logged and the game runs as before.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

// ---------------------------------------------------------------------------
// Settings

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Room,
    Head,
    Frame,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    Auto,
    Fit,
    Metres(f32),
}

/// What turns with the head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookMode {
    Off,
    /// The game's own camera, through its look input (`larp_hle::mouselook`).
    Game,
    /// The per-view block only (`crate::camfind::look_block`).
    Block,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub on: bool,
    pub screen: Screen,
    pub distance: f32,
    pub width: Width,
    pub height: f32,
    pub look: LookMode,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub recenter: String,
    pub dump: String,
    /// Change the value to write the frame map (`crate::vrmap`).
    pub map: String,
    /// Change the value to run one frame's world again (`crate::vrreplay`).
    pub replay: String,
    /// The camera moved sideways, in metres (`crate::camfind::set_eye`).
    pub eye: String,
    /// Change the value to log the main camera's block in full (`crate::camfind::arm_dump`).
    pub camdump: String,
    /// Alternating eyes: half the eye distance, then the motion factor (`crate::camfind::set_alternate`).
    pub alternate: String,
    /// Alternating eyes: an upscaler history per eye (`crate::camfind::set_eye_history`).
    pub eyehistory: String,
    /// Alternating eyes: show the eyes as complete pairs only.
    pub pair: bool,
    /// Alternating eyes: the newest frame for both eyes, the other made by depth.
    pub hybrid: bool,
    pub view_depth: bool,
    pub srgb: bool,
    pub colour: bool,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    pub scale: f32,
    /// 0 off, 1 on, -1 eyes swapped.
    pub stereo: i32,
    pub ipd: f32,
    pub depth: f32,
    pub hud_flat: bool,
    pub steps: u32,
    pub search: bool,
    pub closest: f32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            on: false,
            screen: Screen::Room,
            distance: 2.5,
            width: Width::Auto,
            height: 0.0,
            look: LookMode::Off,
            yaw: 1.0,
            pitch: 1.0,
            roll: 0.0,
            recenter: String::new(),
            dump: String::new(),
            map: String::new(),
            replay: String::new(),
            eye: String::new(),
            camdump: String::new(),
            alternate: String::new(),
            eyehistory: String::new(),
            pair: false,
            hybrid: false,
            view_depth: false,
            srgb: true,
            colour: true,
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            scale: 0.5,
            stereo: 0,
            ipd: 0.064,
            depth: 1.0,
            hud_flat: true,
            steps: 16,
            search: false,
            closest: 0.5,
        }
    }
}

fn switch(v: &str) -> Option<bool> {
    match v {
        "on" | "1" | "yes" | "true" => Some(true),
        "off" | "0" | "no" | "false" => Some(false),
        _ => None,
    }
}

fn number(v: &str, lo: f32, hi: f32) -> Option<f32> {
    v.parse::<f32>().ok().filter(|x| x.is_finite()).map(|x| x.clamp(lo, hi))
}

/// The settings file's text: `key = value` lines, `#` comments; unknown or
/// bad lines keep the default. A file that does not say `vr = ...` is on.
pub fn parse(text: &str) -> Settings {
    let mut s = Settings { on: true, ..Settings::default() };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once(['=', ':']) else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().to_ascii_lowercase();
        let v = value.as_str();
        match key.as_str() {
            "vr" => s.on = switch(v).unwrap_or(s.on),
            "screen" => {
                s.screen = match v {
                    "head" => Screen::Head,
                    "frame" => Screen::Frame,
                    "room" => Screen::Room,
                    _ => s.screen,
                }
            }
            "distance" => s.distance = number(v, 0.3, 50.0).unwrap_or(s.distance),
            "width" => {
                s.width = match v {
                    "auto" => Width::Auto,
                    "fit" => Width::Fit,
                    _ => number(v, 0.1, 100.0).map(Width::Metres).unwrap_or(s.width),
                }
            }
            "height" => s.height = number(v, -10.0, 10.0).unwrap_or(s.height),
            "look" => {
                s.look = match v {
                    "game" => LookMode::Game,
                    "block" => LookMode::Block,
                    _ => match switch(v) {
                        Some(true) => LookMode::Game,
                        Some(false) => LookMode::Off,
                        None => s.look,
                    },
                }
            }
            "yaw" => s.yaw = number(v, -4.0, 4.0).unwrap_or(s.yaw),
            "pitch" => s.pitch = number(v, -4.0, 4.0).unwrap_or(s.pitch),
            "roll" => s.roll = number(v, -4.0, 4.0).unwrap_or(s.roll),
            "recenter" | "recentre" => s.recenter = value.clone(),
            "dump" => s.dump = value.clone(),
            "map" => s.map = value.clone(),
            "replay" => s.replay = value.clone(),
            "eye" => s.eye = value.clone(),
            "camdump" => s.camdump = value.clone(),
            "alternate" => s.alternate = value.clone(),
            "eyehistory" => s.eyehistory = value.clone(),
            "pair" => s.pair = switch(v).unwrap_or(s.pair),
            "hybrid" => s.hybrid = switch(v).unwrap_or(s.hybrid),
            "view" => s.view_depth = v == "depth",
            "srgb" => s.srgb = switch(v).unwrap_or(s.srgb),
            "colour" | "color" => s.colour = switch(v).unwrap_or(s.colour),
            "brightness" => s.brightness = number(v, -0.5, 0.5).unwrap_or(s.brightness),
            "contrast" => s.contrast = number(v, 0.2, 3.0).unwrap_or(s.contrast),
            "saturation" => s.saturation = number(v, 0.0, 3.0).unwrap_or(s.saturation),
            "gamma" => s.gamma = number(v, 0.3, 3.0).unwrap_or(s.gamma),
            "scale" => s.scale = number(v, 0.25, 1.0).unwrap_or(s.scale),
            "stereo" => {
                s.stereo = match v {
                    "swap" => -1,
                    _ => switch(v).map(i32::from).unwrap_or(s.stereo),
                }
            }
            "ipd" => s.ipd = number(v, 0.0, 0.2).unwrap_or(s.ipd),
            "depth" => s.depth = number(v, 0.0, 5.0).unwrap_or(s.depth),
            "hud" => s.hud_flat = v != "warp",
            "steps" => s.steps = number(v, 4.0, 128.0).map(|x| x as u32).unwrap_or(s.steps),
            "method" => s.search = v == "search",
            "closest" => s.closest = number(v, 0.05, 10.0).unwrap_or(s.closest),
            _ => {}
        }
    }
    s
}

fn settings_file() -> Option<&'static std::path::PathBuf> {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("LARP_VR_FILE").filter(|v| !v.is_empty()).map(std::path::PathBuf::from))
        .as_ref()
}

fn read_settings() -> Settings {
    settings_file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Head maths. Quaternions are (x, y, z, w); matrices for the per-view block
// are row-vector ones (`v·M`), whose rows are the turned axes.

pub type M3 = [[f32; 3]; 3];
pub const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// The column-vector rotation matrix of `q` (`v' = R v`).
pub fn quat_matrix(q: [f32; 4]) -> M3 {
    let [x, y, z, w] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// Yaw (about +y, left positive), pitch (about +x, up positive) and roll
/// (about +z) of `q`, in the order R = Ry·Rx·Rz.
pub fn yaw_pitch_roll(q: [f32; 4]) -> [f32; 3] {
    let r = quat_matrix(q);
    let pitch = (-r[1][2]).clamp(-1.0, 1.0).asin();
    let yaw = r[0][2].atan2(r[2][2]);
    let roll = r[1][0].atan2(r[1][1]);
    [yaw, pitch, roll]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// The quaternion Ry(yaw)·Rx(pitch)·Rz(roll).
pub fn quat_from(yaw: f32, pitch: f32, roll: f32) -> [f32; 4] {
    let qy = [0.0, (yaw / 2.0).sin(), 0.0, (yaw / 2.0).cos()];
    let qx = [(pitch / 2.0).sin(), 0.0, 0.0, (pitch / 2.0).cos()];
    let qz = [0.0, 0.0, (roll / 2.0).sin(), (roll / 2.0).cos()];
    quat_mul(quat_mul(qy, qx), qz)
}

pub fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let r = quat_matrix(q);
    [
        r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
        r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
        r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
    ]
}

/// The head's turn relative to the recentred yaw, scaled: (yaw, pitch, roll).
pub fn relative_turn(q: [f32; 4], centre_yaw: f32, scale: [f32; 3]) -> [f32; 3] {
    let [yaw, pitch, roll] = yaw_pitch_roll(q);
    let mut d = yaw - centre_yaw;
    while d > std::f32::consts::PI {
        d -= 2.0 * std::f32::consts::PI;
    }
    while d < -std::f32::consts::PI {
        d += 2.0 * std::f32::consts::PI;
    }
    [d * scale[0], pitch * scale[1], roll * scale[2]]
}

/// The row-vector matrix (rows: the head's right, up and back in the
/// camera's own axes) of a turn: what `crate::camfind::look_block` takes.
pub fn turn_matrix(turn: [f32; 3]) -> M3 {
    let r = quat_matrix(quat_from(turn[0], turn[1], turn[2]));
    [[r[0][0], r[1][0], r[2][0]], [r[0][1], r[1][1], r[2][1]], [r[0][2], r[1][2], r[2][2]]]
}

/// The quad's width for the settings: `fit` makes the screen cover the
/// game's horizontal field of view (projection x scale `xscale`) at its
/// distance.
pub fn screen_width(s: &Settings, xscale: f32) -> f32 {
    let fit = 2.0 * s.distance / xscale.max(0.1);
    match (s.width, s.screen) {
        (Width::Metres(m), _) => m,
        (Width::Fit, _) => fit,
        (Width::Auto, Screen::Room) => 3.0,
        (Width::Auto, _) => fit,
    }
}

// ---------------------------------------------------------------------------
// Head look, shared with the draw threads (`crate::camfind`).

/// A turn the game camera was given and the head position then (LOCAL).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub turn: [f32; 3],
    pub position: [f32; 3],
}

/// 0 off, 1 game, 2 block ([`LookMode`]).
static LOOK_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Bumped when the turn is re-based (recentre, pause, mode change): the
/// game's look cameras then start again from the current turn.
static LOOK_GEN: AtomicU64 = AtomicU64::new(0);
/// Per look camera of the game: (its block, generation, the turn given).
static GAME_GIVEN: Mutex<Vec<(usize, u64, [f32; 2])>> = Mutex::new(Vec::new());
static GAME_TURNED: AtomicU64 = AtomicU64::new(0);
static LOOK_LIVE: Mutex<Option<Look>> = Mutex::new(None);
static LOOK_TICK: Mutex<Option<(Look, M3)>> = Mutex::new(None);
static LOOK_USED: Mutex<Option<Look>> = Mutex::new(None);
static XSCALE: AtomicU32 = AtomicU32::new(0x3FA8_0000); // 1.3125
static LOOKED: AtomicU64 = AtomicU64::new(0);

fn set_look_mode(mode: LookMode) {
    let m = match mode {
        LookMode::Off => 0,
        LookMode::Game => 1,
        LookMode::Block => 2,
    };
    if LOOK_MODE.swap(m, Ordering::Relaxed) != m {
        LOOK_GEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Whether block head look is on (draws then look at per-view blocks).
#[inline]
pub(crate) fn look_on() -> bool {
    LOOK_MODE.load(Ordering::Relaxed) == 2
}

/// Whether any head look is on.
fn any_look() -> bool {
    LOOK_MODE.load(Ordering::Relaxed) != 0
}

/// Whether `LARP_VR_FILE` is set (the game's look hook is then placed).
pub fn configured() -> bool {
    settings_file().is_some()
}

pub fn wrap(mut a: f32) -> f32 {
    while a > std::f32::consts::PI {
        a -= 2.0 * std::f32::consts::PI;
    }
    while a < -std::f32::consts::PI {
        a += 2.0 * std::f32::consts::PI;
    }
    a
}

/// The head turn since the last call for the game's look camera `block`
/// (heading, pitch in radians, left and up positive), for
/// `larp_hle::mouselook` to add to the camera's look deltas. `None` while
/// game head look is off or the head is not tracked; a camera seen for the
/// first time, or after a re-base, gets (0, 0).
pub fn take_game_turn(block: usize) -> Option<(f32, f32)> {
    if LOOK_MODE.load(Ordering::Relaxed) != 1 {
        return None;
    }
    let live = (*LOOK_LIVE.lock().unwrap_or_else(|e| e.into_inner()))?;
    let delta = given_delta(block, LOOK_GEN.load(Ordering::Relaxed), [live.turn[0], live.turn[1]]);
    *LOOK_USED.lock().unwrap_or_else(|e| e.into_inner()) = Some(live);
    if GAME_TURNED.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!("VR EXPERIMENT: head look: the game's look camera {block:#x} takes the head's turn");
    }
    Some(delta)
}

/// The turn since what camera `block` was last given (and records `now`
/// as given): (0, 0) for a camera new or given in another generation.
fn given_delta(block: usize, generation: u64, now: [f32; 2]) -> (f32, f32) {
    let mut given = GAME_GIVEN.lock().unwrap_or_else(|e| e.into_inner());
    match given.iter_mut().find(|e| e.0 == block) {
        Some(e) if e.1 == generation => {
            let d = (wrap(now[0] - e.2[0]), now[1] - e.2[1]);
            e.2 = now;
            d
        }
        Some(e) => {
            e.1 = generation;
            e.2 = now;
            (0.0, 0.0)
        }
        None => {
            if given.len() >= 16 {
                given.clear();
            }
            given.push((block, generation, now));
            (0.0, 0.0)
        }
    }
}

/// Once per game tick (`crate::camfind::set_camera`): the turn the blocks
/// of this tick get, so all of a frame's passes agree.
pub(crate) fn tick() {
    if !look_on() {
        return;
    }
    let live = *LOOK_LIVE.lock().unwrap_or_else(|e| e.into_inner());
    *LOOK_TICK.lock().unwrap_or_else(|e| e.into_inner()) = live.map(|l| (l, turn_matrix(l.turn)));
}

/// The turn for a per-view block now, if head look is on and tracked.
pub(crate) fn look_now() -> Option<M3> {
    if !look_on() {
        return None;
    }
    let t = *LOOK_TICK.lock().unwrap_or_else(|e| e.into_inner());
    let (look, m) = t?;
    *LOOK_USED.lock().unwrap_or_else(|e| e.into_inner()) = Some(look);
    let n = LOOKED.fetch_add(1, Ordering::Relaxed) + 1;
    if n == 1 {
        tracing::warn!("VR EXPERIMENT: head look: the first per-view block was turned");
    }
    Some(m)
}

/// The projection's x scale seen in a per-view block.
pub(crate) fn note_xscale(x: f32) {
    if x.is_finite() && x > 0.1 && x < 10.0 {
        XSCALE.store(x.to_bits(), Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// The game side: a copy of each presented picture.

struct Com<T>(T);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl<T> Send for Com<T> {}

struct Slots {
    textures: Vec<ID3D12Resource>,
    /// Per slot, the colour without the interface (`crate::hudless`).
    bare: Vec<ID3D12Resource>,
    size: (u32, u32),
    format: DXGI_FORMAT,
    next: usize,
    /// Textures of an earlier size, kept (the VR thread may still copy).
    old: Vec<ID3D12Resource>,
    pending: Option<(usize, Option<Look>, bool, Option<DepthFrame>, u8)>,
}

/// A frame's depth (a texture of ours, common between uses) and how to read
/// it: the part of it the frame drew, its planes, whether it is inverted
/// (near is 1), and the projection's x scale.
#[derive(Clone)]
pub(crate) struct DepthFrame {
    texture: ID3D12Resource,
    render: [u32; 2],
    near: f32,
    far: f32,
    inverted: bool,
}

#[derive(Clone)]
struct Latest {
    texture: ID3D12Resource,
    /// The colour without the interface, when the present had it.
    bare: Option<ID3D12Resource>,
    depth: Option<DepthFrame>,
    value: u64,
    size: (u32, u32),
    format: DXGI_FORMAT,
    look: Option<Look>,
    frame: u64,
}

// ---------------------------------------------------------------------------
// Stereo inputs: the frame's depth at the title's upscaler dispatch, and
// its colour without the interface at its present.

static STEREO_WANTED: AtomicBool = AtomicBool::new(false);

/// Whether depth and the colour without the interface are gathered for
/// the headset's two eyes.
#[inline]
pub(crate) fn stereo_wanted() -> bool {
    STEREO_WANTED.load(Ordering::Relaxed)
}

struct DepthRing {
    textures: Vec<ID3D12Resource>,
    next: usize,
    made_for: (u64, u32, i32),
    old: Vec<ID3D12Resource>,
}

static DEPTH_RING: Mutex<Option<Com<DepthRing>>> = Mutex::new(None);
/// Depth copies by the title list they were recorded into, until it is
/// submitted; then the last submitted, until a present takes it.
static DEPTH_PENDING: Mutex<Vec<(usize, Com<DepthFrame>)>> = Mutex::new(Vec::new());
static DEPTH_SUBMITTED: Mutex<Option<Com<DepthFrame>>> = Mutex::new(None);
/// Leonida VR alternating eyes: each upscaler list's eye until it is
/// submitted, then the eye of the frame about to be presented (0 none,
/// 1 left, 2 right).
static EYE_PENDING: Mutex<Vec<(usize, u8)>> = Mutex::new(Vec::new());
static EYE_SUBMITTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static EYE_MISSES: AtomicU64 = AtomicU64::new(0);
static EYE_HITS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// The newest picture of each eye.
static LATEST_EYES: Mutex<[Option<Com<Latest>>; 2]> = Mutex::new([None, None]);
/// `pair` in vr.txt: show the eyes only as complete pairs (a left picture
/// and the right one after it, swapped in together), so the two eyes never
/// show moments one game frame apart (moving things then wobble between
/// the eyes). Costs one game frame of delay for the left eye.
static PAIR_ON: AtomicBool = AtomicBool::new(false);
/// `hybrid` in vr.txt (with alternating eyes): every headset image from the
/// newest game frame, one eye as it was drawn (a true view), the other made
/// from it by depth, its gaps filled from that eye's own last true frame.
/// Both eyes change with every game frame.
static HYBRID_ON: AtomicBool = AtomicBool::new(false);
static PAIRED_EYES: Mutex<[Option<Com<Latest>>; 2]> = Mutex::new([None, None]);
/// The head looks of the two eye pictures last drawn into the headset image
/// (alternating eyes): each eye's quad is placed where its own picture was
/// drawn looking, and the runtime turns it with the head from there.
static HYBRID_DRAWN: AtomicU64 = AtomicU64::new(0);
static DRAWN_EYE_LOOKS: Mutex<Option<[Option<Look>; 2]>> = Mutex::new(None);
static BARE_AT_PRESENT: Mutex<Option<Com<ID3D12Resource>>> = Mutex::new(None);
static DEPTH_COPIED: AtomicU64 = AtomicU64::new(0);
/// The pass's constants for each eye (its first column), last drawn.
static LAST_CONSTANTS: Mutex<Vec<(u32, [u32; 16])>> = Mutex::new(Vec::new());

/// The pass's last constants, readable.
fn said_constants() -> String {
    let all = LAST_CONSTANTS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    all.iter()
        .map(|(x, c)| {
            let f = |i: usize| f32::from_bits(c[i]);
            format!(
                "eye at x {x}: shift a {:.5} b {:.5}, near {} far {}, inverted {}, flags {}, closest {}, depth uv {:.3}x{:.3}, steps {}",
                f(5),
                f(6),
                f(7),
                f(8),
                c[9],
                c[10],
                f(11),
                f(12),
                f(13),
                c[14]
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The projection x scale for a vertical field of view (radians) and an
/// aspect ratio (width over height).
pub fn xscale_for(fov: f32, aspect: f32) -> Option<f32> {
    let y = 1.0 / (fov / 2.0).tan();
    let x = y / aspect;
    (x.is_finite() && x > 0.1 && x < 10.0).then_some(x)
}

/// At the title's upscaler dispatch (`crate::dlssfg::dispatched`): its
/// depth is copied into a texture of ours on `list`, for the present that
/// follows `title_list`'s submission.
pub(crate) fn dispatched(list: &crate::host::HostList, title_list: crate::object::This, d: &crate::dlssfg::Dispatched) {
    crate::vrmap::upscaler(list);
    crate::vrreplay::upscaler(list);
    if crate::camfind::alternate_on() {
        let key = crate::list::submitted_as(title_list) as usize;
        match crate::camfind::eye_for_jitter(d.jitter, d.render) {
            Some(eye) => {
                let n = EYE_HITS[usize::from(eye)].fetch_add(1, Ordering::Relaxed) + 1;
                if n == 1 || n % 600 == 0 {
                    tracing::warn!(
                        "VR EXPERIMENT: alternating eyes: upscaler frames matched left {} right {}, missed {}, camera frames {}, unjittered camera blocks {}",
                        EYE_HITS[0].load(Ordering::Relaxed),
                        EYE_HITS[1].load(Ordering::Relaxed),
                        EYE_MISSES.load(Ordering::Relaxed),
                        crate::camfind::alternate_frames(),
                        crate::camfind::alternate_unjittered()
                    );
                }
                let mut pending = EYE_PENDING.lock().unwrap_or_else(|e| e.into_inner());
                pending.retain(|(k, _)| *k != key);
                pending.push((key, eye));
                let n = pending.len();
                if n > 16 {
                    pending.drain(..n - 16);
                }
            }
            None => {
                let n = EYE_MISSES.fetch_add(1, Ordering::Relaxed) + 1;
                if n == 1 || n % 300 == 0 {
                    tracing::warn!(
                        "VR EXPERIMENT: alternating eyes: an upscaler frame with no known eye ({n} so far; jitter {:?}, render {:?}, newest camera jitters {:?})",
                        d.jitter,
                        d.render,
                        crate::camfind::recent_jitters(d.render)
                    );
                }
            }
        }
    }
    if !stereo_wanted() {
        return;
    }
    let Some(depth) = crate::resource::host_resource(d.depth) else { return };
    // SAFETY: a live resource.
    let desc = unsafe { depth.GetDesc() };
    let key = (desc.Width, desc.Height, desc.Format.0);
    let mut ring = DEPTH_RING.lock().unwrap_or_else(|e| e.into_inner());
    if ring.as_ref().is_none_or(|r| r.0.made_for != key) {
        let like = depth_copy_desc(desc);
        let mut textures = Vec::new();
        for _ in 0..4 {
            let Some(host) = crate::host::host() else { return };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut t: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            let ok = unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &like, D3D12_RESOURCE_STATE_COMMON, None, &mut t) };
            match (ok, t) {
                (Ok(()), Some(t)) => textures.push(t),
                (r, _) => {
                    tracing::warn!("VR EXPERIMENT: stereo: no depth copy texture ({r:?}); the eyes stay flat");
                    STEREO_WANTED.store(false, Ordering::Relaxed);
                    return;
                }
            }
        }
        tracing::warn!(
            "VR EXPERIMENT: stereo: copying depth {}x{} format {} (render {}x{}, planes {:?}, inverted {}, fov {:.1} deg)",
            desc.Width,
            desc.Height,
            desc.Format.0,
            d.render[0],
            d.render[1],
            d.planes,
            d.depth_inverted,
            d.fov.to_degrees()
        );
        let old = ring.take().map(|r| {
            let mut r = r.0;
            r.old.append(&mut r.textures);
            r.old
        });
        *ring = Some(Com(DepthRing { textures, next: 0, made_for: key, old: old.unwrap_or_default() }));
    }
    let Some(Com(r)) = ring.as_mut() else { return };
    let i = r.next;
    r.next = (i + 1) % r.textures.len();
    let ours = r.textures[i].clone();
    drop(ring);
    const COPY_SOURCE: u32 = 0x800;
    crate::list::uses(list, d.depth, COPY_SOURCE);
    // SAFETY: an open host list; the title's depth in a layout a copy may
    // read (as for frame generation's copy); ours common between uses.
    unsafe {
        list.list.ResourceBarrier(&[crate::host::transition(&ours, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST)]);
        list.list.CopyResource(&ours, depth);
        list.list.ResourceBarrier(&[crate::host::transition(&ours, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
    }
    let [a, b] = d.planes;
    let frame = DepthFrame {
        texture: ours,
        render: d.render,
        near: a.min(b).max(1e-4),
        far: a.max(b),
        inverted: d.depth_inverted,
    };
    // Keyed by the list the submission will name: with VODKA's deferred
    // lists (`crate::list::thin`) that is a list of ours, not the title's
    // (as `crate::dlssfg` keys its own inputs).
    let key = crate::list::submitted_as(title_list) as usize;
    let mut pending = DEPTH_PENDING.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|(k, _)| *k != key);
    if pending.len() >= 8 {
        pending.remove(0);
    }
    pending.push((key, Com(frame)));
    DEPTH_COPIED.fetch_add(1, Ordering::Relaxed);
}

/// The title submits `lists` (`crate::dlssfg::submitted`).
pub(crate) fn submitted(lists: &[crate::object::This]) {
    {
        let mut eyes = EYE_PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if !eyes.is_empty() {
            for &l in lists {
                if let Some(at) = eyes.iter().position(|(k, _)| *k == l as usize) {
                    let (_, eye) = eyes.remove(at);
                    EYE_SUBMITTED.store(eye + 1, Ordering::Relaxed);
                }
            }
        }
    }
    let mut pending = DEPTH_PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if pending.is_empty() {
        return;
    }
    for &l in lists {
        if let Some(at) = pending.iter().position(|(k, _)| *k == l as usize) {
            let (_, frame) = pending.remove(at);
            *DEPTH_SUBMITTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
        }
    }
}

/// At a present (`crate::dlssfg::present`): its colour without the
/// interface, if one was copied (a texture of `crate::hudless`, a copy's
/// destination at rest).
// VODKA has no separate HUD-less capture outside frame generation, so
// nothing calls this there yet and the HUD is warped with the scene
// (as on LarpCity at 1920x1080).
#[allow(dead_code)]
pub(crate) fn hudless_presented(bare: Option<&ID3D12Resource>) {
    if stereo_wanted() {
        *BARE_AT_PRESENT.lock().unwrap_or_else(|e| e.into_inner()) = bare.cloned().map(Com);
    }
}

static COPY_WANTED: AtomicBool = AtomicBool::new(false);
static SLOTS: Mutex<Option<Com<Slots>>> = Mutex::new(None);
static LATEST: Mutex<Option<Com<Latest>>> = Mutex::new(None);
static COPIED: AtomicU64 = AtomicU64::new(0);
static STARTED: std::sync::Once = std::sync::Once::new();

/// Whether the present should copy its picture for the headset. Starts
/// the VR thread the first time, if `LARP_VR_FILE` is set.
pub(crate) fn copy_wanted() -> bool {
    if settings_file().is_some() {
        STARTED.call_once(start);
    }
    COPY_WANTED.load(Ordering::Relaxed)
}

/// Records a copy of `source` (in a copy-source state) into the next of
/// our textures, on the present's open list.
pub(crate) fn record_copy(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, source: &ID3D12Resource) {
    // SAFETY: a live resource.
    let desc = unsafe { source.GetDesc() };
    let size = (desc.Width as u32, desc.Height);
    let mut guard = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|s| s.0.size != size || s.0.format != desc.Format) {
        let mut textures = Vec::new();
        for _ in 0..12 {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let made = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: desc.Width,
                Height: desc.Height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_NONE,
                ..Default::default()
            };
            let mut texture: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            let ok = unsafe {
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &made, D3D12_RESOURCE_STATE_COMMON, None, &mut texture)
            };
            match (ok, texture) {
                (Ok(()), Some(t)) => textures.push(t),
                (r, _) => {
                    tracing::warn!("VR EXPERIMENT: headset: no copy texture ({r:?}); the headset gets no picture");
                    COPY_WANTED.store(false, Ordering::Relaxed);
                    return;
                }
            }
        }
        let bare = textures.split_off(6);
        let old = guard.take().map(|s| {
            let mut s = s.0;
            s.old.append(&mut s.textures);
            s.old.append(&mut s.bare);
            s.old
        });
        tracing::warn!(
            "VR EXPERIMENT: headset: copying the picture at {}x{}, format {}",
            size.0,
            size.1,
            desc.Format.0
        );
        *guard = Some(Com(Slots { textures, bare, size, format: desc.Format, next: 0, old: old.unwrap_or_default(), pending: None }));
    }
    let Some(Com(slots)) = guard.as_mut() else { return };
    let i = slots.next;
    slots.next = (i + 1) % slots.textures.len();
    let target = &slots.textures[i];
    // SAFETY: an open list; our texture (common between uses) and the
    // caller's source in a copy-source state.
    unsafe {
        list.ResourceBarrier(&[crate::host::transition(target, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST)]);
        list.CopyResource(target, source);
        list.ResourceBarrier(&[crate::host::transition(target, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
    }
    let look = if any_look() { *LOOK_USED.lock().unwrap_or_else(|e| e.into_inner()) } else { None };
    // Stereo: the colour without the interface beside it, and the depth.
    let mut has_bare = false;
    let mut depth = None;
    if stereo_wanted() {
        let bare = BARE_AT_PRESENT.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(Com(bare)) = bare {
            // SAFETY: a live resource.
            let bd = unsafe { bare.GetDesc() };
            if (bd.Width as u32, bd.Height) == size {
                let target = &slots.bare[i];
                // SAFETY: an open list; `crate::hudless`'s copy rests as a
                // copy's destination; ours common between uses.
                unsafe {
                    list.ResourceBarrier(&[
                        crate::host::transition(&bare, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE),
                        crate::host::transition(target, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST),
                    ]);
                    list.CopyResource(target, &bare);
                    list.ResourceBarrier(&[
                        crate::host::transition(&bare, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST),
                        crate::host::transition(target, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON),
                    ]);
                }
                has_bare = true;
            }
        }
        depth = DEPTH_SUBMITTED.lock().unwrap_or_else(|e| e.into_inner()).take().map(|d| d.0);
    }
    let eye = EYE_SUBMITTED.swap(0, Ordering::Relaxed);
    slots.pending = Some((i, look, has_bare, depth, eye));
}

/// After the present's list went to the graphics queue, whose fence is now
/// at `value`: the copy recorded last is the newest picture.
pub(crate) fn presented(value: u64, frame: u64) {
    crate::vrmap::presented();
    crate::vrreplay::presented();
    let mut guard = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Com(slots)) = guard.as_mut() else { return };
    let Some((i, look, has_bare, depth, eye)) = slots.pending.take() else { return };
    let latest = Latest {
        texture: slots.textures[i].clone(),
        bare: has_bare.then(|| slots.bare[i].clone()),
        depth,
        value,
        size: slots.size,
        format: slots.format,
        look,
        frame,
    };
    if eye != 0 {
        let mut eyes = LATEST_EYES.lock().unwrap_or_else(|e| e.into_inner());
        eyes[usize::from(eye - 1)] = Some(Com(latest.clone()));
        // A right picture completes the pair begun by the left one before it.
        if eye == 2
            && let Some(Com(l)) = &eyes[0]
            && l.frame < latest.frame
        {
            *PAIRED_EYES.lock().unwrap_or_else(|e| e.into_inner()) = [Some(Com(l.clone())), Some(Com(latest.clone()))];
        }
    }
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Com(latest));
    COPIED.fetch_add(1, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// The OpenXR side (`xr/xrbridge.c`), on a thread of its own.

unsafe extern "C" {
    fn xrb_error() -> *const std::ffi::c_char;
    fn xrb_instance(luid_low: *mut u32, luid_high: *mut i32, min_level: *mut i32, runtime: *mut u8, len: i32) -> i32;
    fn xrb_system_name(out: *mut u8, len: i32) -> i32;
    fn xrb_session(device: *mut std::ffi::c_void, queue: *mut std::ffi::c_void) -> i32;
    fn xrb_formats(out: *mut i64, cap: i32) -> i32;
    fn xrb_swapchain(format: i64, width: u32, height: u32, images: *mut *mut std::ffi::c_void, cap: i32) -> i32;
    fn xrb_drop_swapchain();
    fn xrb_poll(running: *mut i32, space_changed: *mut i32) -> i32;
    fn xrb_wait(time: *mut i64, should_render: *mut i32, pose: *mut f32, pose_valid: *mut i32) -> i32;
    fn xrb_acquire(index: *mut u32) -> i32;
    fn xrb_release() -> i32;
    fn xrb_end(
        time: i64,
        show: i32,
        in_view: i32,
        pose: *const f32,
        pose_right: *const f32,
        size: *const f32,
        width: u32,
        height: u32,
        stereo: i32,
    ) -> i32;
    fn xrb_request_exit();
    fn xrb_close();
}

fn error() -> String {
    // SAFETY: a static, NUL-terminated buffer of the bridge.
    unsafe { std::ffi::CStr::from_ptr(xrb_error()) }.to_string_lossy().into_owned()
}

fn text(buf: &[u8]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// The swapchain formats to try for a picture of `format`, best first.
pub fn swapchain_formats(format: DXGI_FORMAT, srgb: bool) -> Vec<DXGI_FORMAT> {
    let pair = |linear: DXGI_FORMAT, gamma: DXGI_FORMAT| if srgb { vec![gamma, linear] } else { vec![linear, gamma] };
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_TYPELESS => {
            pair(DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)
        }
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_TYPELESS => {
            pair(DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB)
        }
        DXGI_FORMAT_B8G8R8X8_UNORM | DXGI_FORMAT_B8G8R8X8_UNORM_SRGB | DXGI_FORMAT_B8G8R8X8_TYPELESS => {
            pair(DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM_SRGB)
        }
        DXGI_FORMAT_R10G10B10A2_UNORM | DXGI_FORMAT_R10G10B10A2_TYPELESS => vec![DXGI_FORMAT_R10G10B10A2_UNORM],
        DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS => vec![DXGI_FORMAT_R16G16B16A16_FLOAT],
        other => vec![other],
    }
}

struct Chain {
    images: Vec<ID3D12Resource>,
    size: (u32, u32),
    format: DXGI_FORMAT,
    /// What the chain was made for: the picture's size and format, the
    /// colour setting, and whether it is drawn into (then its size is the
    /// picture's times `scale`).
    made_for: ((u32, u32), DXGI_FORMAT, bool, bool, u32, bool),
    /// Render target views of the images, when drawn into; the last view
    /// is the cache's.
    rtvs: Option<(ID3D12DescriptorHeap, usize, u32)>,
    /// What the pass draws, once per game frame (rests as a copy source);
    /// each headset frame copies it into its image.
    cache: Option<ID3D12Resource>,
    /// The game frame and settings the cache holds.
    cached: Option<(u64, Vec<u32>)>,
}

const COLOUR_SOURCE: &str = r#"
Texture2D<float4> picture : register(t0);
Texture2D<float4> bare : register(t1);
Texture2D<float> depth : register(t2);
// Leonida VR hybrid: the other eye's last true picture, for the gaps a
// near edge uncovers (flags 32).
Texture2D<float4> fill : register(t3);
SamplerState smooth : register(s0);
SamplerState nearest : register(s1);
cbuffer Params : register(b0) {
    float brightness;
    float contrast;
    float saturation;
    float gamma;
    uint linear_out;
    float shift_a;      // an eye's shift in uv: shift_a - shift_b / z
    float shift_b;
    float near_z;
    float far_z;
    uint inverted;
    uint flags;         // 1: depth, 2: the colour without the interface, 4: flat interface, 8: search, 16: show the depth read, 32: gaps from fill
    float zmin;
    float2 depth_uv;    // picture uv to depth uv
    uint steps;
    float hud_threshold;
};
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
float3 tone(float3 v) {
    v = (v - 0.5) * contrast + 0.5 + brightness;
    float l = dot(v, float3(0.2126, 0.7152, 0.0722));
    v = lerp(float3(l, l, l), v, saturation);
    v = pow(saturate(v), gamma);
    if (linear_out != 0) {
        v = v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4);
    }
    return v;
}
float view_z(float2 uv) {
    float d = depth.SampleLevel(nearest, saturate(uv) * depth_uv, 0);
    float z;
    if (inverted != 0) {
        z = far_z > 1e6 ? near_z / max(d, 1e-9) : near_z * far_z / max(d * (far_z - near_z) + near_z, 1e-9);
    } else {
        z = near_z * far_z / max(far_z - d * (far_z - near_z), 1e-9);
    }
    return max(z, zmin);
}
// 1/z from the depth, filtered and averaged over a depth pixel either
// side: an eye's shift is linear in 1/z, so this blends the shift, and an
// edge becomes a short ramp the picture stretches over.
float inv_z_smooth(float2 uv) {
    float dw, dh;
    depth.GetDimensions(dw, dh);
    float dx = 0.5 / max(dw * depth_uv.x, 1.0);
    float sum = 0.0;
    for (int k = -1; k <= 1; k += 2) {
        float2 at = saturate(float2(uv.x + float(k) * dx, uv.y)) * depth_uv;
        float d = depth.SampleLevel(smooth, at, 0);
        float z;
        if (inverted != 0) {
            z = far_z > 1e6 ? near_z / max(d, 1e-9) : near_z * far_z / max(d * (far_z - near_z) + near_z, 1e-9);
        } else {
            z = near_z * far_z / max(far_z - d * (far_z - near_z), 1e-9);
        }
        sum += 1.0 / max(z, zmin);
    }
    return sum * 0.5;
}
float4 texel(Corner c) : SV_Target {
    float2 u = c.uv;
    float3 shown = picture.SampleLevel(smooth, u, 0).rgb;
    if ((flags & 16) != 0) {
        // What the pass reads as distance: white 1 m and nearer, 1/z.
        float g = (flags & 1) != 0 ? saturate(inv_z_smooth(u)) : 0.0;
        float3 grey = float3(g, g, g);
        if (linear_out != 0) {
            grey = grey <= 0.04045 ? grey / 12.92 : pow((grey + 0.055) / 1.055, 2.4);
        }
        return float4(grey, 1.0);
    }
    if ((flags & 1) == 0) {
        return float4(tone(shown), 1.0);
    }
    bool has_bare = (flags & 2) != 0;
    if (has_bare && (flags & 4) != 0) {
        float3 b = bare.SampleLevel(smooth, u, 0).rgb;
        if (any(abs(shown - b) > hud_threshold)) {
            return float4(tone(shown), 1.0);
        }
    }
    if ((flags & 8) == 0) {
        // Fast: over the smoothed depth (continuous, so a surface is always
        // met), march from the nearest shift towards the farthest and stop
        // at the first surface met, the nearest; then bisect.
        // f is >= 0 at the near end for the right eye (b > 0) and <= 0 for
        // the left (b < 0): g = f signed so that it starts >= 0.
        float sg = shift_b >= 0.0 ? 1.0 : -1.0;
        float ta = shift_a - shift_b / zmin;
        float tb = shift_a;
        uint m = max(steps, 2u);
        float prev = ta;
        bool hit = false;
        for (uint k = 1; k <= m; k++) {
            float t = lerp(shift_a - shift_b / zmin, shift_a, float(k) / float(m));
            float f = sg * ((shift_a - shift_b * inv_z_smooth(float2(u.x - t, u.y))) - t);
            if (!hit && f <= 0.0) {
                ta = prev;
                tb = t;
                hit = true;
            }
            prev = t;
        }
        for (uint j = 0; j < 5; j++) {
            float tm = 0.5 * (ta + tb);
            float fm = sg * ((shift_a - shift_b * inv_z_smooth(float2(u.x - tm, u.y))) - tm);
            if (fm > 0.0) {
                ta = tm;
            } else {
                tb = tm;
            }
        }
        float2 fu = float2(u.x - 0.5 * (ta + tb), u.y);
        float3 fc = has_bare ? bare.SampleLevel(smooth, fu, 0).rgb : picture.SampleLevel(smooth, fu, 0).rgb;
        return float4(tone(fc), 1.0);
    }
    // The picture's point s that lands on u: s + shift(z(s)) = u. Steps go
    // from the shift of the farthest depth to that of the nearest, each
    // assuming a shift t and looking at s = u - t; a sign change of
    // f(t) = shift(z(u - t)) - t between steps is bisected, and kept if f
    // is near zero there (a surface, not the jump at an edge); the nearest
    // such surface wins. None (a gap behind a near edge): the farthest
    // point looked at, the first from the far side among equals.
    float t_far = shift_a;
    float t_near = shift_a - shift_b / zmin;
    float span = abs(t_near - t_far);
    uint n = max(steps, 2u);
    // A surface lands within a third of a pixel of u.
    float pw, ph;
    picture.GetDimensions(pw, ph);
    float tol = 0.3 / max(pw, 1.0);
    float found_z = 1e30;
    float found_s = 0.0;
    bool found = false;
    float far_z_seen = -1.0;
    float far_s = u.x - shift_a;
    // The far side of the last edge passed: a gap is filled from beside
    // it, not from the farthest thing in the row (the sky).
    bool edge_seen = false;
    float edge_s = 0.0;
    float prev_f = 0.0;
    float prev_t = 0.0;
    for (uint i = 0; i <= n; i++) {
        float t = lerp(t_far, t_near, float(i) / float(n));
        float s = u.x - t;
        float z = view_z(float2(s, u.y));
        float f = (shift_a - shift_b / z) - t;
        if (z > far_z_seen) {
            far_z_seen = z;
            far_s = s;
        }
        if (i > 0 && (prev_f <= 0.0) != (f <= 0.0)) {
            float ta = prev_t;
            float fa = prev_f;
            float tb = t;
            for (uint k = 0; k < 8; k++) {
                float tm = 0.5 * (ta + tb);
                float fm = (shift_a - shift_b / view_z(float2(u.x - tm, u.y))) - tm;
                if ((fa <= 0.0) == (fm <= 0.0)) {
                    ta = tm;
                    fa = fm;
                } else {
                    tb = tm;
                }
            }
            float tc = 0.5 * (ta + tb);
            float sc = u.x - tc;
            float zc = view_z(float2(sc, u.y));
            // Either side's depth within a quarter of the other's: one
            // sloped surface between two pixels, not an edge.
            float za = view_z(float2(u.x - ta, u.y));
            float zb = view_z(float2(u.x - tb, u.y));
            bool smooth_step = max(za, zb) < 1.25 * min(za, zb);
            if (abs((shift_a - shift_b / zc) - tc) <= tol || smooth_step) {
                if (zc < found_z) {
                    found_z = zc;
                    found_s = sc;
                    found = true;
                }
            } else {
                edge_seen = true;
                edge_s = u.x - (za > zb ? ta : tb);
            }
        }
        prev_f = f;
        prev_t = t;
    }
    // A gap is filled from one pixel of the background, never blended
    // with the near edge beside it.
    float2 su = float2(found ? found_s : (edge_seen ? edge_s : far_s), u.y);
    float3 col;
    if (found) {
        col = has_bare ? bare.SampleLevel(smooth, su, 0).rgb : picture.SampleLevel(smooth, su, 0).rgb;
    } else if ((flags & 32) != 0) {
        // Hybrid: what this eye really saw there, a frame ago.
        col = fill.SampleLevel(smooth, u, 0).rgb;
    } else {
        col = has_bare ? bare.SampleLevel(nearest, su, 0).rgb : picture.SampleLevel(nearest, su, 0).rgb;
    }
    return float4(tone(col), 1.0);
}
"#;

/// The colour pass: draws the picture into the headset image with the
/// brightness, contrast, saturation and gamma of the settings.
struct Colour {
    root: ID3D12RootSignature,
    views: ID3D12DescriptorHeap,
    step: u32,
    pipelines: Vec<(DXGI_FORMAT, ID3D12PipelineState)>,
}

impl Colour {
    fn new(device: &ID3D12Device) -> windows::core::Result<Colour> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 4,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 16 },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let linear = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let mut point = linear;
        point.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
        point.ShaderRegister = 1;
        let samplers = [linear, point];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: samplers.len() as u32,
            pStaticSamplers: samplers.as_ptr(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at live data; the blob's bytes are
        // used before it is dropped; plain creation.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: 4 * 8,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Colour { root, views, step: device.GetDescriptorHandleIncrementSize(kind), pipelines: Vec::new() })
        }
    }

    fn pipeline(&mut self, device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<ID3D12PipelineState> {
        if let Some((_, p)) = self.pipelines.iter().find(|(f, _)| *f == format) {
            return Ok(p.clone());
        }
        use windows::core::s;
        let vs = crate::host::compile(COLOUR_SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(COLOUR_SOURCE, s!("texel"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        let pipeline: ID3D12PipelineState = unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)?
        };
        self.pipelines.push((format, pipeline.clone()));
        Ok(pipeline)
    }
}

/// The format a picture of `format` is read in by the colour pass: its
/// plain (not sRGB-decoding) form, so the shader sees the stored values.
fn read_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_B8G8R8X8_UNORM_SRGB | DXGI_FORMAT_B8G8R8X8_TYPELESS => DXGI_FORMAT_B8G8R8X8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        other => other,
    }
}

/// The sideways shift of an eye's picture, in the picture's width (uv):
/// a point at view depth `z` moves by `a - b / z`. For an eye `eye`
/// metres right of centre looking at a screen `width` metres wide at
/// `distance`: on the screen's plane the point moves by
/// `eye (1 - distance / z)`, nothing at the screen's distance and the
/// eye's whole offset at infinity.
pub fn eye_shift(eye: f32, distance: f32, width: f32) -> [f32; 2] {
    let w = width.max(1e-3);
    [eye / w, eye * distance / w]
}

/// Our copy of a title depth texture described by `desc`: a plain texture
/// of the depth's typeless family, which shaders can read whatever the
/// title's format.
fn depth_copy_desc(desc: D3D12_RESOURCE_DESC) -> D3D12_RESOURCE_DESC {
    let mut like = desc;
    like.Alignment = 0;
    like.Flags = D3D12_RESOURCE_FLAG_NONE;
    like.MipLevels = 1;
    like.Format = depth_typeless(desc.Format);
    like
}

/// The typeless family of a depth format, for a copy shaders can read.
fn depth_typeless(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_TYPELESS,
        DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24G8_TYPELESS,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32G8X24_TYPELESS,
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R16_UNORM => DXGI_FORMAT_R16_TYPELESS,
        other => other,
    }
}

/// The format a depth texture of `format` is read in.
fn depth_read_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_R24G8_TYPELESS => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_R32G8X24_TYPELESS => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R16_TYPELESS => DXGI_FORMAT_R16_UNORM,
        other => other,
    }
}

/// The headset image's size for a picture of `size` drawn at `scale`.
pub fn scaled_size(size: (u32, u32), scale: f32) -> (u32, u32) {
    let s = scale.clamp(0.25, 1.0);
    (((size.0 as f32 * s).round() as u32).max(16), ((size.1 as f32 * s).round() as u32).max(16))
}

struct Session {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    fenced: u64,
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>,
    next_list: usize,
    chain: Option<Chain>,
    /// The colour pass, once made (`Err`: it could not be; copies then).
    colour: Option<Result<Colour, ()>>,
    device: ID3D12Device,
    running: bool,
    centre: Option<(f32, [f32; 3])>,
    recenter: String,
    dump: String,
    dumps: u32,
    shown: u64,
    skipped: u64,
    last_report: Instant,
    last_frame: u64,
    repeats: u64,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Our copies, and the runtime's, finish before the swapchain goes.
        drain_queue(&self.queue, &self.fence, &mut self.fenced);
    }
}

fn start() {
    let built = std::thread::Builder::new().name("larp vr".into()).spawn(run);
    match built {
        Ok(_) => tracing::warn!(
            "VR EXPERIMENT: headset thread started; settings read live from {}",
            settings_file().map(|p| p.display().to_string()).unwrap_or_default()
        ),
        Err(e) => tracing::warn!("VR EXPERIMENT: headset thread not started: {e}"),
    }
}

fn run() {
    let mut session: Option<Session> = None;
    let mut settings = Settings::default();
    let mut read_at = Instant::now() - Duration::from_secs(10);
    let mut retry_at = Instant::now();
    let mut last_error = String::new();
    let mut maps = 0u32;
    let mut maps_seen = 0u32;
    let mut replays = 0u32;
    loop {
        if read_at.elapsed() >= Duration::from_millis(500) {
            let next = read_settings();
            if next != settings {
                tracing::warn!("VR EXPERIMENT: headset settings now {next:?}");
            }
            // Leonida VR: a changed `map` value writes one frame's map
            // (`crate::vrmap`); the value read at start only sets the base.
            if next.map != settings.map && maps_seen > 0 {
                maps += 1;
                crate::vrmap::arm(maps);
            }
            if next.alternate != settings.alternate && !next.alternate.is_empty() {
                crate::camfind::set_alternate(&next.alternate);
            }
            if HYBRID_ON.load(Ordering::Relaxed) != next.hybrid {
                HYBRID_ON.store(next.hybrid, Ordering::Relaxed);
                tracing::warn!(
                    "VR EXPERIMENT: hybrid eyes {}",
                    if next.hybrid { "on: both eyes from the newest frame, the other eye by depth" } else { "off" }
                );
            }
            if next.pair != settings.pair || PAIR_ON.load(Ordering::Relaxed) != next.pair {
                PAIR_ON.store(next.pair, Ordering::Relaxed);
                tracing::warn!("VR EXPERIMENT: alternating eyes shown {}", if next.pair { "as complete pairs" } else { "each as it comes" });
            }
            if next.eyehistory != settings.eyehistory && !next.eyehistory.is_empty() {
                crate::camfind::set_eye_history(&next.eyehistory);
            }
            if next.camdump != settings.camdump && !settings.camdump.is_empty() {
                crate::camfind::arm_dump();
            }
            if next.eye != settings.eye && !next.eye.is_empty() {
                crate::camfind::set_eye(&next.eye);
            }
            if next.replay != settings.replay && !settings.replay.is_empty() && maps_seen > 0 {
                replays += 1;
                crate::vrreplay::arm(replays);
            }
            maps_seen += 1;
            settings = next;
            read_at = Instant::now();
            if !(settings.on && session.as_ref().is_some_and(|s| s.running)) {
                set_look_mode(LookMode::Off);
            }
        }
        if !settings.on {
            if session.take().is_some() {
                close("switched off in the settings file");
            }
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let Some(s) = session.as_mut() else {
            if Instant::now() >= retry_at {
                match open(&settings) {
                    Ok(s) => {
                        session = Some(s);
                        last_error.clear();
                    }
                    Err(e) => {
                        if e != last_error {
                            tracing::warn!("VR EXPERIMENT: headset not started: {e} (trying again every 5 s; the game runs normally)");
                            last_error = e;
                        }
                        // SAFETY: the bridge's own clean-up.
                        unsafe { xrb_close() };
                        retry_at = Instant::now() + Duration::from_secs(5);
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(250));
            }
            continue;
        };
        match frame(s, &settings) {
            Ok(()) => {}
            Err(e) => {
                tracing::warn!("VR EXPERIMENT: headset session ended: {e}");
                session = None;
                close("ended");
                retry_at = Instant::now() + Duration::from_secs(5);
            }
        }
    }
}

fn close(why: &str) {
    COPY_WANTED.store(false, Ordering::Relaxed);
    set_look_mode(LookMode::Off);
    STEREO_WANTED.store(false, Ordering::Relaxed);
    LOOK_GEN.fetch_add(1, Ordering::Relaxed);
    *LOOK_LIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *LOOK_TICK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // SAFETY: the bridge's own clean-up (the GPU copies were waited for).
    unsafe {
        xrb_request_exit();
        xrb_close();
    }
    tracing::warn!("VR EXPERIMENT: headset session closed ({why})");
}

fn open(settings: &Settings) -> Result<Session, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let device = host.device.clone();
    let (mut low, mut high, mut level) = (0u32, 0i32, 0i32);
    let mut runtime = [0u8; 160];
    // SAFETY: plain out-pointers into our locals.
    if unsafe { xrb_instance(&mut low, &mut high, &mut level, runtime.as_mut_ptr(), runtime.len() as i32) } == 0 {
        return Err(error());
    }
    let mut name = [0u8; 160];
    // SAFETY: as above.
    unsafe { xrb_system_name(name.as_mut_ptr(), name.len() as i32) };
    // SAFETY: a live device.
    let luid = unsafe { device.GetAdapterLuid() };
    if luid.LowPart != low || luid.HighPart != high {
        return Err(format!(
            "the headset wants another graphics card (LUID {high:x}:{low:x}, the game's is {:x}:{:x})",
            luid.HighPart, luid.LowPart
        ));
    }
    // SAFETY: plain creation.
    let queue: ID3D12CommandQueue = unsafe {
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .map_err(|e| format!("no queue: {e}"))?;
    // SAFETY: plain creation.
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.map_err(|e| format!("no fence: {e}"))?;
    let mut lists = Vec::new();
    for _ in 0..3 {
        // SAFETY: plain creation.
        let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }
            .map_err(|e| format!("no allocator: {e}"))?;
        // SAFETY: plain creation; closed at once.
        let list: ID3D12GraphicsCommandList = unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }
            .map_err(|e| format!("no list: {e}"))?;
        // SAFETY: an open list.
        unsafe { list.Close() }.map_err(|e| format!("list: {e}"))?;
        lists.push((allocator, list, 0));
    }
    // SAFETY: live device and queue, borrowed for the session's life (we
    // keep `queue`; the host keeps the device).
    if unsafe { xrb_session(device.as_raw(), queue.as_raw()) } == 0 {
        return Err(error());
    }
    tracing::warn!(
        "VR EXPERIMENT: headset session made: runtime {}, headset {}, screen {:?}",
        text(&runtime),
        text(&name),
        settings.screen
    );
    Ok(Session {
        queue,
        fence,
        fenced: 0,
        lists,
        next_list: 0,
        chain: None,
        colour: None,
        device: device.clone(),
        running: false,
        centre: None,
        recenter: settings.recenter.clone(),
        dump: settings.dump.clone(),
        dumps: 0,
        shown: 0,
        skipped: 0,
        last_report: Instant::now(),
        last_frame: 0,
        repeats: 0,
    })
}

/// Makes the swapchain again if the picture or the colour settings changed.
fn ensure_chain(s: &mut Session, latest: &Latest, settings: &Settings) -> Result<(), String> {
    if settings.colour && s.colour.is_none() {
        s.colour = Some(Colour::new(&s.device).map_err(|e| {
            tracing::warn!("VR EXPERIMENT: headset colour pass not made ({e}); plain copies instead");
        }));
    }
    let draw = settings.colour && matches!(s.colour, Some(Ok(_)));
    let scale_key = if draw { (settings.scale * 1000.0) as u32 } else { 1000 };
    let stereo = draw && settings.stereo != 0;
    let made_for = (latest.size, latest.format, settings.srgb, draw, scale_key, stereo);
    if s.chain.as_ref().is_some_and(|c| c.made_for == made_for) {
        return Ok(());
    }
    // Everything on our queue has run (ours and the runtime's) before the
    // old images go: `xrb_swapchain` destroys the old swapchain at once.
    drain_queue(&s.queue, &s.fence, &mut s.fenced);
    s.chain = None;
    let mut offered = [0i64; 64];
    // SAFETY: our buffer and its length.
    let n = unsafe { xrb_formats(offered.as_mut_ptr(), offered.len() as i32) }.max(0) as usize;
    let offered = &offered[..n];
    // Drawn: any 8-bit colour format; copied: one the picture copies into.
    let want = if draw {
        if settings.srgb {
            vec![DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UNORM]
        } else {
            vec![DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB]
        }
    } else {
        swapchain_formats(latest.format, settings.srgb)
    };
    let Some(format) = want.iter().copied().find(|f| offered.contains(&i64::from(f.0))) else {
        return Err(format!("the runtime offers no swapchain format for picture format {} (it offers {offered:?})", latest.format.0));
    };
    let size = if draw { scaled_size(latest.size, settings.scale) } else { latest.size };
    let size = if stereo { (size.0 * 2, size.1) } else { size };
    let mut raw = [std::ptr::null_mut(); 8];
    // SAFETY: our buffer and its length.
    let got = unsafe { xrb_swapchain(i64::from(format.0), size.0, size.1, raw.as_mut_ptr(), raw.len() as i32) };
    if got <= 0 {
        return Err(error());
    }
    let images = raw[..got as usize]
        .iter()
        // SAFETY: the runtime's live textures, borrowed; `clone` holds them.
        .filter_map(|p| unsafe { ID3D12Resource::from_raw_borrowed(p) }.cloned())
        .collect::<Vec<_>>();
    let rtvs = if draw {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_RTV;
        // SAFETY: plain creation; views of the live images into our heap.
        unsafe {
            let heap: ID3D12DescriptorHeap = s
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: images.len() as u32 + 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                    NodeMask: 0,
                })
                .map_err(|e| format!("no target view heap: {e}"))?;
            let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let step = s.device.GetDescriptorHandleIncrementSize(kind);
            for (i, image) in images.iter().enumerate() {
                let view = D3D12_RENDER_TARGET_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_RTV { MipSlice: 0, PlaneSlice: 0 } },
                };
                s.device.CreateRenderTargetView(image, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + i * step as usize });
            }
            Some((heap, start, step))
        }
    } else {
        None
    };
    let cache = rtvs.as_ref().and_then(|(_, start, step)| {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size.0),
            Height: size.1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut t: Option<ID3D12Resource> = None;
        // SAFETY: plain creation; a view of it into our heap's last slot.
        unsafe {
            s.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_SOURCE, None, &mut t)
                .ok()?;
            let t = t?;
            s.device.CreateRenderTargetView(&t, None, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + images.len() * *step as usize });
            Some(t)
        }
    });
    tracing::warn!(
        "VR EXPERIMENT: headset swapchain {}x{}, format {} ({} images, {}) for picture {}x{} format {}",
        size.0,
        size.1,
        format.0,
        images.len(),
        if stereo { "colour pass, two eyes side by side" } else if draw { "colour pass" } else { "plain copy" },
        latest.size.0,
        latest.size.1,
        latest.format.0
    );
    s.chain = Some(Chain { images, size, format, made_for, rtvs, cache, cached: None });
    Ok(())
}

/// Reads subresource `sub` of `texture` (in `state`) back: its bytes, row
/// pitch, width, height and the footprint's format.
fn read_back(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    texture: &ID3D12Resource,
    sub: u32,
    state: D3D12_RESOURCE_STATES,
) -> Result<(Vec<u8>, usize, u32, u32, DXGI_FORMAT), String> {
    let e = |w: &'static str| move |x: windows::core::Error| format!("{w}: {x}");
    // SAFETY: plain creation, recording and a mapped read after the fence.
    unsafe {
        let desc = texture.GetDesc();
        let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut rows = 0u32;
        let mut row_size = 0u64;
        let mut total = 0u64;
        device.GetCopyableFootprints(&desc, sub, 1, 0, Some(&mut layout), Some(&mut rows), Some(&mut row_size), Some(&mut total));
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let bdesc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: total,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &bdesc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer).map_err(e("buffer"))?;
        let buffer = buffer.ok_or("no buffer")?;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(e("allocator"))?;
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).map_err(e("list"))?;
        let copy_source = D3D12_RESOURCE_STATE_COPY_SOURCE;
        if state != copy_source {
            list.ResourceBarrier(&[crate::host::transition(texture, state, copy_source)]);
        }
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: layout },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        if state != copy_source {
            list.ResourceBarrier(&[crate::host::transition(texture, copy_source, state)]);
        }
        list.Close().map_err(e("close"))?;
        queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().map_err(e("cast"))?)]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(e("fence"))?;
        queue.Signal(&fence, 1).map_err(e("signal"))?;
        wait_fence(&fence, 1);
        let mut data = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut data)).map_err(e("map"))?;
        let bytes = std::slice::from_raw_parts(data.cast::<u8>(), total as usize).to_vec();
        buffer.Unmap(0, None);
        Ok((bytes, layout.Footprint.RowPitch as usize, layout.Footprint.Width, rows, layout.Footprint.Format))
    }
}

/// Saves the headset picture (`stereo-dump-N.ppm`) and the frame's depth
/// as distance (`depth-dump-N.pgm`: white near, black far, 1 m and nearer
/// white) into `dir`; says the depth's spread.
fn dump_pictures(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    picture: Option<&ID3D12Resource>,
    depth: Option<&DepthFrame>,
    dir: &std::path::Path,
    n: u32,
) -> Result<String, String> {
    let mut said = Vec::new();
    if let Some(picture) = picture {
        let (bytes, pitch, w, h, format) = read_back(device, queue, picture, 0, D3D12_RESOURCE_STATE_COPY_SOURCE)?;
        let bgr = matches!(format, DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB);
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = &bytes[y * pitch + x * 4..y * pitch + x * 4 + 3];
                if bgr {
                    out.extend_from_slice(&[p[2], p[1], p[0]]);
                } else {
                    out.extend_from_slice(p);
                }
            }
        }
        let path = dir.join(format!("stereo-dump-{n}.ppm"));
        std::fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))?;
        said.push(format!("picture {w}x{h} to {}", path.display()));
    } else {
        said.push("no picture (the pass is not drawing)".into());
    }
    let Some(d) = depth else {
        said.push("no depth with this frame".into());
        return Ok(said.join("; "));
    };
    let (bytes, pitch, w, h, format) = read_back(device, queue, &d.texture, 0, D3D12_RESOURCE_STATE_COMMON)?;
    let (rw, rh) = (d.render[0].min(w) as usize, d.render[1].min(h) as usize);
    let texel = |x: usize, y: usize| -> f32 {
        let at = y * pitch;
        match format {
            DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_D16_UNORM => {
                f32::from(u16::from_le_bytes([bytes[at + x * 2], bytes[at + x * 2 + 1]])) / 65535.0
            }
            DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => {
                let v = u32::from_le_bytes([bytes[at + x * 4], bytes[at + x * 4 + 1], bytes[at + x * 4 + 2], bytes[at + x * 4 + 3]]);
                (v & 0xFF_FFFF) as f32 / 16_777_215.0
            }
            _ => f32::from_le_bytes([bytes[at + x * 4], bytes[at + x * 4 + 1], bytes[at + x * 4 + 2], bytes[at + x * 4 + 3]]),
        }
    };
    let (n_, f_) = (d.near, if d.far.is_finite() { d.far } else { 1e30 });
    let to_z = |v: f32| -> f32 {
        if d.inverted {
            if f_ > 1e6 { n_ / v.max(1e-9) } else { n_ * f_ / (v * (f_ - n_) + n_).max(1e-9) }
        } else {
            n_ * f_ / (f_ - v * (f_ - n_)).max(1e-9)
        }
    };
    let mut zs = Vec::with_capacity(rw * rh);
    let mut out = format!("P5\n{rw} {rh}\n255\n").into_bytes();
    let mut raw_min = f32::MAX;
    let mut raw_max = f32::MIN;
    for y in 0..rh {
        for x in 0..rw {
            let v = texel(x, y);
            raw_min = raw_min.min(v);
            raw_max = raw_max.max(v);
            let z = to_z(v);
            zs.push(z);
            out.push((255.0 / z.max(1.0)).clamp(0.0, 255.0) as u8);
        }
    }
    let path = dir.join(format!("depth-dump-{n}.pgm"));
    std::fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))?;
    zs.sort_by(f32::total_cmp);
    let q = |f: f32| zs.get(((zs.len() as f32 - 1.0) * f) as usize).copied().unwrap_or(0.0);
    said.push(format!(
        "depth {rw}x{rh} of {w}x{h} format {} (copy of {}), raw {raw_min:.6}..{raw_max:.6}, distance m: 5% {:.2}, 25% {:.2}, median {:.2}, 75% {:.2}, 95% {:.2}; near {} far {} inverted {}; to {}",
        format.0,
        // SAFETY: a live resource.
        unsafe { d.texture.GetDesc() }.Format.0,
        q(0.05),
        q(0.25),
        q(0.5),
        q(0.75),
        q(0.95),
        d.near,
        d.far,
        d.inverted,
        path.display()
    ));
    Ok(said.join("; "))
}

/// Waits until the card has run everything on our queue: our copies and
/// the runtime's own work there. SteamVR's OpenXR runtime puts its copy of
/// each released swapchain image on the queue the session was given, after
/// our last signal, so waiting for that signal alone can let a swapchain be
/// destroyed while the card still reads its images (a device removal: seen
/// once in three switches of `colour` on SteamVR, 13 December 2026).
fn drain_queue(queue: &ID3D12CommandQueue, fence: &ID3D12Fence, fenced: &mut u64) {
    *fenced += 1;
    // SAFETY: our queue and fence.
    if unsafe { queue.Signal(fence, *fenced) }.is_ok() {
        wait_fence(fence, *fenced);
    } else {
        *fenced -= 1;
        wait_fence(fence, *fenced);
    }
}

fn wait_fence(fence: &ID3D12Fence, value: u64) {
    // SAFETY: a live fence; a null event makes the call wait.
    unsafe {
        if fence.GetCompletedValue() < value {
            let _ = fence.SetEventOnCompletion(value, HANDLE::default());
        }
    }
}

/// One headset frame: events, wait, head, copy, quad.
fn frame(s: &mut Session, settings: &Settings) -> Result<(), String> {
    let (mut running, mut changed) = (0i32, 0i32);
    // SAFETY: out-pointers into our locals.
    if unsafe { xrb_poll(&mut running, &mut changed) } == 0 {
        return Err(error());
    }
    if (running != 0) != s.running {
        s.running = running != 0;
        tracing::warn!("VR EXPERIMENT: headset session {}", if s.running { "running" } else { "paused" });
    }
    COPY_WANTED.store(s.running, Ordering::Relaxed);
    if changed != 0 || settings.recenter != s.recenter {
        s.centre = None;
        s.recenter = settings.recenter.clone();
        LOOK_GEN.fetch_add(1, Ordering::Relaxed);
    }
    if !s.running {
        set_look_mode(LookMode::Off);
        if LOOK_LIVE.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
            LOOK_GEN.fetch_add(1, Ordering::Relaxed);
        }
        std::thread::sleep(Duration::from_millis(50));
        return Ok(());
    }
    set_look_mode(settings.look);
    STEREO_WANTED.store(settings.stereo != 0 && settings.colour, Ordering::Relaxed);
    let (mut time, mut render, mut valid) = (0i64, 0i32, 0i32);
    let mut pose = [0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
    // SAFETY: out-pointers into our locals.
    if unsafe { xrb_wait(&mut time, &mut render, pose.as_mut_ptr(), &mut valid) } == 0 {
        return Err(error());
    }
    let q = [pose[0], pose[1], pose[2], pose[3]];
    let position = [pose[4], pose[5], pose[6]];
    if valid != 0 && s.centre.is_none() {
        s.centre = Some((yaw_pitch_roll(q)[0], position));
        tracing::warn!("VR EXPERIMENT: headset recentred (yaw {:.1} deg)", yaw_pitch_roll(q)[0].to_degrees());
    }
    // As frame.c: one predicted time, and a frame with an untracked head
    // gives the game no new turn (it keeps the last one).
    if valid != 0
        && let Some((centre, _)) = s.centre
    {
        let roll = if settings.look == LookMode::Block { settings.roll } else { 0.0 };
        let turn = if settings.look != LookMode::Off { relative_turn(q, centre, [settings.yaw, settings.pitch, roll]) } else { [0.0; 3] };
        *LOOK_LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Look { turn, position });
    }
    let latest = LATEST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|l| l.0.clone());
    let mut show = false;
    let mut layer = [0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
    let mut layer_right: Option<[f32; 7]> = None;
    let mut size = [1f32, 1.0];
    let in_view = settings.screen == Screen::Head;
    if render != 0
        && let Some(latest) = latest.as_ref()
        && let Some((centre_yaw, centre_pos)) = s.centre
    {
        ensure_chain(s, latest, settings)?;
        let width = screen_width(settings, f32::from_bits(XSCALE.load(Ordering::Relaxed)));
        size = [width, width * latest.size.1 as f32 / latest.size.0.max(1) as f32];
        let ahead = [0.0, settings.height, -settings.distance];
        let place = |orientation: [f32; 4], from: [f32; 3]| {
            let at = rotate(orientation, ahead);
            [orientation[0], orientation[1], orientation[2], orientation[3], from[0] + at[0], from[1] + at[1], from[2] + at[2]]
        };
        layer = match settings.screen {
            Screen::Head => [0.0, 0.0, 0.0, 1.0, ahead[0], ahead[1], ahead[2]],
            Screen::Room => place(quat_from(centre_yaw, 0.0, 0.0), centre_pos),
            Screen::Frame => match latest.look {
                Some(l) => place(quat_from(centre_yaw + l.turn[0], l.turn[1], l.turn[2]), l.position),
                None => place(quat_from(centre_yaw, 0.0, 0.0), centre_pos),
            },
        };
        show = copy_to_chain(s, latest, settings, size[0])?;
        // Leonida VR alternating eyes: the right eye's quad where its own
        // picture was drawn looking (the left's in `layer`).
        if settings.screen == Screen::Frame
            && let Some(looks) = *DRAWN_EYE_LOOKS.lock().unwrap_or_else(|e| e.into_inner())
        {
            let at = |l: Option<Look>| match l {
                Some(l) => place(quat_from(centre_yaw + l.turn[0], l.turn[1], l.turn[2]), l.position),
                None => place(quat_from(centre_yaw, 0.0, 0.0), centre_pos),
            };
            layer = at(looks[0]);
            layer_right = Some(at(looks[1]));
        }
        if settings.dump != s.dump {
            s.dump = settings.dump.clone();
            s.dumps += 1;
            let dir = settings_file().and_then(|f| f.parent()).map(|d| d.to_path_buf()).unwrap_or_default();
            wait_fence(&s.fence, s.fenced);
            let cache = s.chain.as_ref().and_then(|c| c.cache.clone());
            match dump_pictures(&s.device, &s.queue, cache.as_ref(), latest.depth.as_ref(), &dir, s.dumps) {
                Ok(said) => tracing::warn!("VR EXPERIMENT: dump {}: {said}; pass: {}", s.dumps, said_constants()),
                Err(e) => tracing::warn!("VR EXPERIMENT: dump {} failed: {e}", s.dumps),
            }
        }
        if latest.frame == s.last_frame {
            s.repeats += 1;
        }
        s.last_frame = latest.frame;
    }
    // SAFETY: plain values and pointers into our locals.
    let (w, h) = s.chain.as_ref().map(|c| c.size).unwrap_or((1, 1));
    let two = s.chain.as_ref().is_some_and(|c| c.made_for.5);
    let right_ptr = layer_right.as_ref().map_or(std::ptr::null(), |r| r.as_ptr());
    if unsafe { xrb_end(time, i32::from(show), i32::from(in_view), layer.as_ptr(), right_ptr, size.as_ptr(), w, h, i32::from(two)) } == 0 {
        return Err(error());
    }
    if show {
        s.shown += 1;
    } else {
        s.skipped += 1;
    }
    if s.last_report.elapsed() >= Duration::from_secs(10) {
        let live = *LOOK_LIVE.lock().unwrap_or_else(|e| e.into_inner());
        let turn = live.map(|l| l.turn).unwrap_or_default();
        tracing::warn!(
            "VR EXPERIMENT: headset: {} frames shown ({} repeated a game frame), {} skipped, {} game pictures copied; \
             stereo {} (last frame: depth {}, without HUD {}), look {:?} ({} blocks turned, {} game camera turns, {} depth copies), turn yaw {:.1} pitch {:.1} roll {:.1} deg, screen {:?} {:.2}x{:.2} m",
            s.shown,
            s.repeats,
            s.skipped,
            COPIED.load(Ordering::Relaxed),
            settings.stereo,
            latest.as_ref().is_some_and(|l| l.depth.is_some()),
            latest.as_ref().is_some_and(|l| l.bare.is_some()),
            settings.look,
            LOOKED.load(Ordering::Relaxed),
            GAME_TURNED.load(Ordering::Relaxed),
            DEPTH_COPIED.load(Ordering::Relaxed),
            turn[0].to_degrees(),
            turn[1].to_degrees(),
            turn[2].to_degrees(),
            settings.screen,
            size[0],
            size[1]
        );
        s.shown = 0;
        s.skipped = 0;
        s.repeats = 0;
        s.last_report = Instant::now();
    }
    Ok(())
}

/// One eye's part of the headset image: its columns and its shift
/// ([`eye_shift`]; zero: no stereo).
#[derive(Clone, Copy, Debug)]
struct Eye {
    x: u32,
    width: u32,
    shift: [f32; 2],
}

/// What the colour pass reads: the picture (common state), the colour
/// without the interface and the depth when stereo has them.
struct PassInputs<'a> {
    picture: &'a ID3D12Resource,
    picture_format: DXGI_FORMAT,
    bare: Option<&'a ID3D12Resource>,
    depth: Option<&'a DepthFrame>,
    /// Hybrid eyes: the other eye's last true picture, for gaps.
    fill: Option<&'a ID3D12Resource>,
}

/// What the pass does to the colour, and how it looks for depth.
#[derive(Clone, Copy)]
struct PassLook {
    tone: [f32; 4],
    srgb_target: bool,
    hud_flat: bool,
    steps: u32,
    search: bool,
    closest: f32,
    view_depth: bool,
}

/// Records the colour pass into `target` (`height` rows), once per eye,
/// using descriptors `slot` of the pass's heap.
///
/// # Safety
/// An open list; live resources, common between uses; the slot not in use
/// by work in flight.
#[allow(clippy::too_many_arguments)]
unsafe fn record_colour(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    colour: &Colour,
    pipeline: &ID3D12PipelineState,
    slot: usize,
    inputs: &PassInputs,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    height: u32,
    eyes: &[Eye],
    look: PassLook,
) {
    let srv = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let bare = inputs.bare.unwrap_or(inputs.picture);
    let read = [
        (inputs.picture, read_format(inputs.picture_format)),
        (bare, read_format(inputs.picture_format)),
        match inputs.depth {
            // SAFETY: a live resource.
            Some(d) => (&d.texture, depth_read_format(unsafe { d.texture.GetDesc() }.Format)),
            None => (inputs.picture, read_format(inputs.picture_format)),
        },
        (inputs.fill.unwrap_or(inputs.picture), read_format(inputs.picture_format)),
    ];
    let mut flags = 0u32;
    if inputs.fill.is_some() {
        flags |= 32;
    }
    let (mut near, mut far, mut inverted, mut depth_uv) = (0.05f32, f32::INFINITY, 1u32, [1.0f32, 1.0]);
    if let Some(d) = inputs.depth {
        flags |= 1;
        near = d.near;
        far = if d.far.is_finite() { d.far } else { 1e30 };
        inverted = u32::from(d.inverted);
        // SAFETY: a live resource.
        let dd = unsafe { d.texture.GetDesc() };
        depth_uv = [d.render[0] as f32 / dd.Width.max(1) as f32, d.render[1] as f32 / dd.Height.max(1) as f32];
    }
    if inputs.bare.is_some() {
        flags |= 2;
    }
    if look.hud_flat {
        flags |= 4;
    }
    if look.search {
        flags |= 8;
    }
    if look.view_depth {
        flags |= 16;
    }
    // SAFETY: the caller's promise.
    unsafe {
        let base = 4 * slot;
        let cpu0 = colour.views.GetCPUDescriptorHandleForHeapStart().ptr;
        for (k, (resource, format)) in read.iter().enumerate() {
            let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu0 + (base + k) * colour.step as usize };
            device.CreateShaderResourceView(*resource, Some(&srv(*format)), cpu);
        }
        let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: colour.views.GetGPUDescriptorHandleForHeapStart().ptr + (base as u64) * u64::from(colour.step),
        };
        let mut distinct: Vec<&ID3D12Resource> = Vec::new();
        for (r, _) in &read {
            if !distinct.iter().any(|d| d.as_raw() == r.as_raw()) {
                distinct.push(r);
            }
        }
        let to: Vec<_> = distinct
            .iter()
            .map(|r| crate::host::transition(r, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE))
            .collect();
        list.ResourceBarrier(&to);
        list.SetDescriptorHeaps(&[Some(colour.views.clone())]);
        list.SetGraphicsRootSignature(&colour.root);
        list.SetPipelineState(pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        LAST_CONSTANTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for eye in eyes {
            let eye_flags = if eye.shift == [0.0, 0.0] { flags & !1 } else { flags };
            let constants = [
                look.tone[0].to_bits(),
                look.tone[1].to_bits(),
                look.tone[2].to_bits(),
                look.tone[3].to_bits(),
                u32::from(look.srgb_target),
                eye.shift[0].to_bits(),
                eye.shift[1].to_bits(),
                near.to_bits(),
                far.to_bits(),
                inverted,
                eye_flags,
                look.closest.to_bits(),
                depth_uv[0].to_bits(),
                depth_uv[1].to_bits(),
                look.steps,
                0.02f32.to_bits(),
            ];
            list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
            LAST_CONSTANTS.lock().unwrap_or_else(|e| e.into_inner()).push((eye.x, constants));
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: eye.x as f32,
                TopLeftY: 0.0,
                Width: eye.width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: eye.x as i32,
                top: 0,
                right: (eye.x + eye.width) as i32,
                bottom: height as i32,
            }]);
            list.DrawInstanced(3, 1, 0, 0);
        }
        let back: Vec<_> = distinct
            .iter()
            .map(|r| crate::host::transition(r, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COMMON))
            .collect();
        list.ResourceBarrier(&back);
    }
}

/// Draws (or copies) the newest picture into the next swapchain image, on
/// our queue, behind the game's graphics fence.
fn copy_to_chain(s: &mut Session, latest: &Latest, settings: &Settings, quad_width: f32) -> Result<bool, String> {
    let Some(chain) = s.chain.as_ref() else { return Ok(false) };
    let stereo = chain.made_for.5;
    let mut index = 0u32;
    // SAFETY: an out-pointer.
    if unsafe { xrb_acquire(&mut index) } == 0 {
        return Err(error());
    }
    let Some(image) = chain.images.get(index as usize).cloned() else {
        // SAFETY: the image acquired above.
        unsafe { xrb_release() };
        return Ok(false);
    };
    let (size, format) = (chain.size, chain.format);
    let target = chain.rtvs.as_ref().map(|(_, start, step)| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + index as usize * *step as usize });
    let cache = chain.cache.clone();
    let cache_rtv = chain.rtvs.as_ref().map(|(_, start, step)| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + chain.images.len() * *step as usize });
    let key = (
        latest.frame,
        [
            settings.brightness,
            settings.contrast,
            settings.saturation,
            settings.gamma,
            settings.ipd,
            settings.depth,
            settings.distance,
            quad_width,
            settings.closest,
            settings.stereo as f32,
            settings.steps as f32,
            f32::from(u8::from(settings.hud_flat)),
            f32::from(u8::from(settings.search)),
            f32::from(u8::from(settings.view_depth)),
        ]
        .iter()
        .map(|v| v.to_bits())
        .collect::<Vec<u32>>(),
    );
    let fresh = chain.cached.as_ref() != Some(&key);
    let slot = s.next_list;
    s.next_list = (slot + 1) % s.lists.len();
    wait_fence(&s.fence, s.lists[slot].2);
    let pipeline = match (target, s.colour.as_mut()) {
        (Some(_), Some(Ok(colour))) => match colour.pipeline(&s.device, format) {
            Ok(p) => Some(p),
            Err(e) => {
                // SAFETY: the image acquired above.
                unsafe { xrb_release() };
                return Err(format!("colour pipeline: {e}"));
            }
        },
        _ => None,
    };
    let colour = match s.colour.as_ref() {
        Some(Ok(c)) => Some(c),
        _ => None,
    };
    let (allocator, list, _) = &s.lists[slot];
    // SAFETY: an allocator whose last list has run; our list, image (in
    // the render target state, as OpenXR hands D3D12 images), heaps and
    // texture.
    let recorded = unsafe {
        allocator.Reset().and_then(|()| list.Reset(allocator, None)).map(|()| match (pipeline.as_ref(), colour, target) {
            (Some(pipeline), Some(colour), Some(target)) => {
                let srgb_target = matches!(format, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB);
                let look = PassLook {
                    tone: [settings.brightness, settings.contrast, settings.saturation, settings.gamma],
                    srgb_target,
                    hud_flat: settings.hud_flat,
                    steps: settings.steps,
                    search: settings.search,
                    closest: settings.closest,
                    view_depth: settings.view_depth,
                };
                let inputs = PassInputs {
                    picture: &latest.texture,
                    picture_format: latest.format,
                    bare: if stereo { latest.bare.as_ref() } else { None },
                    depth: if stereo { latest.depth.as_ref() } else { None },
                    fill: None,
                };
                // Leonida VR alternating eyes: each half from its eye's newest picture.
                let alt = if stereo && crate::camfind::alternate_on() {
                    let eyes = if PAIR_ON.load(Ordering::Relaxed) && !HYBRID_ON.load(Ordering::Relaxed) { &PAIRED_EYES } else { &LATEST_EYES };
                    let eyes = eyes.lock().unwrap_or_else(|e| e.into_inner());
                    match (&eyes[0], &eyes[1]) {
                        (Some(l), Some(r)) => Some((l.0.clone(), r.0.clone())),
                        _ => None,
                    }
                } else {
                    None
                };
                // Hybrid: the newest frame (eye `e`) and the other eye's last true one.
                let hybrid = match &alt {
                    Some((l, r)) if HYBRID_ON.load(Ordering::Relaxed) => {
                        let (newest, other, e) = if l.frame >= r.frame { (l, r, 0u8) } else { (r, l, 1u8) };
                        newest.depth.is_some().then(|| (newest.clone(), other.clone(), e))
                    }
                    _ => None,
                };
                *DRAWN_EYE_LOOKS.lock().unwrap_or_else(|e| e.into_inner()) = match (&hybrid, &alt) {
                    (Some((n, _, _)), _) => Some([n.look, n.look]),
                    (None, Some((l, r))) => Some([l.look, r.look]),
                    _ => None,
                };
                if hybrid.is_some() {
                    let n = HYBRID_DRAWN.fetch_add(1, Ordering::Relaxed) + 1;
                    if n == 1 || n % 2700 == 0 {
                        tracing::warn!("VR EXPERIMENT: hybrid eyes: {n} headset images drawn (one true eye, one by depth)");
                    }
                }
                let draw = |rtv: D3D12_CPU_DESCRIPTOR_HANDLE, eyes: &[Eye]| match (&hybrid, &alt) {
                    (Some((n, o, e)), _) => {
                        let half = size.0 / 2;
                        // The true eye as drawn; the other moved by the whole
                        // distance between the cameras (2 x the alternate
                        // half), as parallel cameras see it: no shift far
                        // away, baseline x focal / z near.
                        let b = crate::camfind::alternate_half() * f32::from_bits(XSCALE.load(Ordering::Relaxed));
                        // From left to right near things move left (+b), from right to left the other way.
                        let b = if *e == 0 { b } else { -b };
                        let (true_x, other_x) = if *e == 0 { (0, half) } else { (half, 0) };
                        let ti = PassInputs { picture: &n.texture, picture_format: n.format, bare: None, depth: None, fill: None };
                        let oi = PassInputs {
                            picture: &n.texture,
                            picture_format: n.format,
                            bare: n.bare.as_ref(),
                            depth: n.depth.as_ref(),
                            fill: Some(&o.texture),
                        };
                        let mut found_look = look;
                        found_look.search = true;
                        record_colour(&s.device, list, colour, pipeline, slot, &ti, rtv, size.1, &[Eye { x: true_x, width: half, shift: [0.0, 0.0] }], look);
                        record_colour(&s.device, list, colour, pipeline, slot + 3, &oi, rtv, size.1, &[Eye { x: other_x, width: half, shift: [0.0, b] }], found_look);
                    }
                    (None, Some((l, r))) => {
                        let half = size.0 / 2;
                        let li = PassInputs { picture: &l.texture, picture_format: l.format, bare: None, depth: None, fill: None };
                        let ri = PassInputs { picture: &r.texture, picture_format: r.format, bare: None, depth: None, fill: None };
                        record_colour(&s.device, list, colour, pipeline, slot, &li, rtv, size.1, &[Eye { x: 0, width: half, shift: [0.0, 0.0] }], look);
                        record_colour(&s.device, list, colour, pipeline, slot + 3, &ri, rtv, size.1, &[Eye { x: half, width: half, shift: [0.0, 0.0] }], look);
                    }
                    (None, None) => record_colour(&s.device, list, colour, pipeline, slot, &inputs, rtv, size.1, eyes, look),
                };
                let eyes: Vec<Eye> = if stereo {
                    let half = size.0 / 2;
                    let sign = if settings.stereo < 0 { -1.0 } else { 1.0 };
                    let e = sign * settings.ipd * settings.depth / 2.0;
                    vec![
                        Eye { x: 0, width: half, shift: eye_shift(-e, settings.distance, quad_width) },
                        Eye { x: half, width: half, shift: eye_shift(e, settings.distance, quad_width) },
                    ]
                } else {
                    vec![Eye { x: 0, width: size.0, shift: [0.0, 0.0] }]
                };
                match (cache.as_ref(), cache_rtv) {
                    (Some(cache), Some(cache_rtv)) => {
                        if fresh {
                            list.ResourceBarrier(&[crate::host::transition(
                                cache,
                                D3D12_RESOURCE_STATE_COPY_SOURCE,
                                D3D12_RESOURCE_STATE_RENDER_TARGET,
                            )]);
                            draw(cache_rtv, &eyes);
                            list.ResourceBarrier(&[crate::host::transition(
                                cache,
                                D3D12_RESOURCE_STATE_RENDER_TARGET,
                                D3D12_RESOURCE_STATE_COPY_SOURCE,
                            )]);
                        }
                        list.ResourceBarrier(&[crate::host::transition(
                            &image,
                            D3D12_RESOURCE_STATE_RENDER_TARGET,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                        )]);
                        list.CopyResource(&image, cache);
                        list.ResourceBarrier(&[crate::host::transition(
                            &image,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            D3D12_RESOURCE_STATE_RENDER_TARGET,
                        )]);
                    }
                    _ => draw(target, &eyes),
                }
            }
            _ => {
                list.ResourceBarrier(&[
                    crate::host::transition(&image, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST),
                    crate::host::transition(&latest.texture, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE),
                ]);
                list.CopyResource(&image, &latest.texture);
                list.ResourceBarrier(&[
                    crate::host::transition(&image, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET),
                    crate::host::transition(&latest.texture, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON),
                ]);
            }
        })
        .and_then(|()| list.Close())
    };
    if let Err(e) = recorded {
        // SAFETY: the image acquired above.
        unsafe { xrb_release() };
        return Err(format!("copy list: {e}"));
    }
    // A plain copy needs the image the picture's size.
    let game_fence = crate::host::host().map(|h| h.vr_graphics_fence());
    s.fenced += 1;
    s.lists[slot].2 = s.fenced;
    let list = &s.lists[slot].1;
    // SAFETY: our queue and closed list; the host's fence.
    let sent = unsafe {
        if let Some(f) = game_fence.as_ref() {
            s.queue.Wait(f, latest.value).ok();
        }
        s.queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().map_err(|e| e.to_string())?)]);
        s.queue.Signal(&s.fence, s.fenced)
    };
    // SAFETY: the image acquired above.
    if unsafe { xrb_release() } == 0 {
        return Err(error());
    }
    sent.map_err(|e| format!("signal: {e}"))?;
    if let Some(chain) = s.chain.as_mut()
        && chain.cache.is_some()
    {
        chain.cached = Some(key);
    }
    Ok(true)
}

/// Clean-up when settings say off is handled by `close`; the swapchain
/// alone can go with `xrb_drop_swapchain` (kept for completeness).
#[allow(dead_code)]
fn drop_chain() {
    // SAFETY: the bridge's own clean-up.
    unsafe { xrb_drop_swapchain() };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn parses_the_settings_file() {
        let s = parse("vr = on\nscreen = frame # comment\ndistance=3\nwidth = fit\nlook = on\nyaw = 0.5\nrecenter = 2\nsrgb = off\nbogus\n");
        assert!(s.on && s.look == LookMode::Game && !s.srgb);
        assert_eq!(parse("look = block").look, LookMode::Block);
        assert_eq!(parse("look = game").look, LookMode::Game);
        assert_eq!(parse("look = off").look, LookMode::Off);
        let c = parse("contrast = 1.2\nsaturation = 9\nscale = 0.1\ncolour = off\nbrightness = -0.1");
        assert!(!c.colour && c.contrast == 1.2 && c.saturation == 3.0 && c.scale == 0.25 && c.brightness == -0.1);
        assert_eq!(s.screen, Screen::Frame);
        assert_eq!(s.distance, 3.0);
        assert_eq!(s.width, Width::Fit);
        assert_eq!(s.yaw, 0.5);
        assert_eq!(s.recenter, "2");
        assert_eq!(parse("").screen, Screen::Room);
        assert!(parse("").on);
        assert!(!parse("vr = off").on);
        assert_eq!(parse("width = 4").width, Width::Metres(4.0));
        assert_eq!(parse("distance = nan").distance, 2.5);
        assert!(!Settings::default().on);
    }

    #[test]
    fn game_cameras_get_the_turn_since_their_last_call() {
        // A new camera starts at zero; then gets the turn since; another
        // camera keeps its own account; a new generation re-bases.
        assert_eq!(given_delta(0x100, 7, [0.1, 0.0]), (0.0, 0.0));
        let (h, p) = given_delta(0x100, 7, [0.3, -0.1]);
        assert!(close(h, 0.2) && close(p, -0.1));
        assert_eq!(given_delta(0x200, 7, [0.3, -0.1]), (0.0, 0.0));
        let (h, _) = given_delta(0x100, 7, [0.3, -0.1]);
        assert!(close(h, 0.0));
        assert_eq!(given_delta(0x100, 8, [1.0, 0.0]), (0.0, 0.0));
        // Across the back the yaw wraps.
        given_delta(0x300, 7, [3.1, 0.0]);
        let (h, _) = given_delta(0x300, 7, [-3.1, 0.0]);
        assert!(close(h, 2.0 * std::f32::consts::PI - 6.2), "{h}");
    }

    #[test]
    fn yaw_pitch_roll_round_trip() {
        for &(y, p, r) in &[(0.3f32, -0.2f32, 0.1f32), (-2.5, 0.7, -0.4), (0.0, 0.0, 0.0), (3.0, -1.2, 0.0)] {
            let got = yaw_pitch_roll(quat_from(y, p, r));
            assert!(close(got[0], y) && close(got[1], p) && close(got[2], r), "{got:?} vs {y} {p} {r}");
        }
    }

    #[test]
    fn turning_left_looks_left() {
        // Yaw left by 90°: the head's forward (-z) points to the camera's left (-x).
        let m = turn_matrix([std::f32::consts::FRAC_PI_2, 0.0, 0.0]);
        // Row 2 is the head's back axis in camera axes; forward is its negation.
        let forward = [-m[2][0], -m[2][1], -m[2][2]];
        assert!(close(forward[0], -1.0) && close(forward[1], 0.0) && close(forward[2], 0.0), "{forward:?}");
        // Pitch up: forward gains +y.
        let m = turn_matrix([0.0, 0.3, 0.0]);
        assert!(-m[2][1] > 0.29);
    }

    #[test]
    fn relative_turn_wraps_and_scales() {
        let q = quat_from(3.0, 0.2, 0.1);
        let t = relative_turn(q, -3.0, [1.0, 0.5, 0.0]);
        assert!(close(t[0], 6.0 - 2.0 * std::f32::consts::PI), "{t:?}");
        assert!(close(t[1], 0.1) && close(t[2], 0.0));
    }

    #[test]
    fn fit_width_covers_the_field_of_view() {
        let s = Settings { distance: 2.0, width: Width::Fit, ..Settings::default() };
        assert!(close(screen_width(&s, 1.3125), 4.0 / 1.3125));
        let room = Settings { width: Width::Auto, ..Settings::default() };
        assert_eq!(screen_width(&room, 1.3125), 3.0);
        let head = Settings { width: Width::Auto, screen: Screen::Head, distance: 1.0, ..Settings::default() };
        assert!(close(screen_width(&head, 2.0), 1.0));
    }

    /// Runs the colour pass on this PC's graphics card: a 2×2 picture
    /// cleared to (0.25, 0.5, 0.75) is drawn into a 2×2 target with `tone`;
    /// the first pixel's bytes. `None` without a D3D12 device.
    fn colour_pass_on_the_card(target_format: DXGI_FORMAT, tone: [f32; 4]) -> Option<[u8; 4]> {
        // SAFETY: plain creation and recording on our own objects; the
        // readback is mapped after the fence says the work has run.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            windows::Win32::Graphics::Direct3D12::D3D12CreateDevice(
                None,
                windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0,
                &mut device,
            )
            .ok()?;
            let device = device?;
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            let texture = |format: DXGI_FORMAT, state: D3D12_RESOURCE_STATES| {
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: 2,
                    Height: 2,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                };
                let mut t: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut t).ok()?;
                t
            };
            let source = texture(DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_STATE_RENDER_TARGET)?;
            let target = texture(target_format, D3D12_RESOURCE_STATE_RENDER_TARGET)?;
            let rtvs: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 2, ..Default::default() })
                .ok()?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
            let rtv0 = rtvs.GetCPUDescriptorHandleForHeapStart();
            let rtv1 = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: rtv0.ptr + step };
            device.CreateRenderTargetView(&source, None, rtv0);
            device.CreateRenderTargetView(&target, None, rtv1);
            list.ClearRenderTargetView(rtv0, &[0.25, 0.5, 0.75, 1.0], None);
            list.ResourceBarrier(&[crate::host::transition(&source, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COMMON)]);
            let mut colour = Colour::new(&device).ok()?;
            let pipeline = colour.pipeline(&device, target_format).expect("the colour pipeline");
            let srgb = target_format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
            let inputs = PassInputs { picture: &source, picture_format: DXGI_FORMAT_R8G8B8A8_UNORM, bare: None, depth: None, fill: None };
            let look = PassLook { tone, srgb_target: srgb, hud_flat: true, steps: 32, search: false, closest: 0.2, view_depth: false };
            record_colour(&device, &list, &colour, &pipeline, 0, &inputs, rtv1, 2, &[Eye { x: 0, width: 2, shift: [0.0, 0.0] }], look);
            // Read the target back (rows 256 bytes apart).
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 512,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut buffer: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer).ok()?;
            let buffer = buffer?;
            list.ResourceBarrier(&[crate::host::transition(&target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: target_format, Width: 2, Height: 2, Depth: 1, RowPitch: 256 },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&target),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.Close().ok()?;
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().ok()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            queue.Signal(&fence, 1).ok()?;
            wait_fence(&fence, 1);
            assert!(device.GetDeviceRemovedReason().is_ok(), "the card was lost");
            let mut data = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data)).ok()?;
            let px = std::slice::from_raw_parts(data.cast::<u8>(), 4);
            let out = [px[0], px[1], px[2], px[3]];
            buffer.Unmap(0, None);
            Some(out)
        }
    }

    /// Runs one eye of the stereo pass on the card over a 64×1 strip whose
    /// red is four times its column, with depth `z` per column (inverted,
    /// infinite far, near 0.05) and shift `shift`; the red of each output
    /// column. `None` without a D3D12 device.
    fn stereo_on_the_card(z: &dyn Fn(usize) -> f32, shift: [f32; 2], search: bool) -> Option<Vec<u8>> {
        stereo_on_the_card_with(z, shift, search, None, 0.2, 32)
    }

    /// As [`stereo_on_the_card`]; with `title` (a depth format and a
    /// depth-stencil view format), the depth is instead a texture of that
    /// format cleared to the depth of `z(0)` everywhere and copied as the
    /// game's is ([`depth_copy_desc`]).
    fn stereo_on_the_card_with(
        z: &dyn Fn(usize) -> f32,
        shift: [f32; 2],
        search: bool,
        title: Option<(DXGI_FORMAT, DXGI_FORMAT)>,
        closest: f32,
        steps: u32,
    ) -> Option<Vec<u8>> {
        const W: usize = 64;
        // SAFETY: plain creation and recording on our own objects; buffers
        // mapped while no work uses them.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            windows::Win32::Graphics::Direct3D12::D3D12CreateDevice(
                None,
                windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0,
                &mut device,
            )
            .ok()?;
            let device = device?;
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            let texture = |format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES| {
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: W as u64,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: flags,
                    ..Default::default()
                };
                let mut t: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut t).ok()?;
                t
            };
            let buffer = |kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| {
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 1024,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                };
                let mut b: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut b).ok()?;
                b
            };
            let picture = texture(DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let mut _title_depth = None;
            let depth = match title {
                None => texture(DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?,
                Some((format, view)) => {
                    let t = texture(format, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_STATE_DEPTH_WRITE)?;
                    let dsvs: ID3D12DescriptorHeap = device
                        .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
                        .ok()?;
                    let dsv = dsvs.GetCPUDescriptorHandleForHeapStart();
                    let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                        Format: view,
                        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    };
                    device.CreateDepthStencilView(&t, Some(&desc), dsv);
                    list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL, 0.05 / z(0), 0, None);
                    list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                    let mut ours: Option<ID3D12Resource> = None;
                    device
                        .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &depth_copy_desc(t.GetDesc()), D3D12_RESOURCE_STATE_COPY_DEST, None, &mut ours)
                        .ok()?;
                    let ours = ours?;
                    list.CopyResource(&ours, &t);
                    _title_depth = Some((t, dsvs));
                    ours
                }
            };
            let target = texture(DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_STATE_RENDER_TARGET)?;
            let upload = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)?;
            let readback = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let mut data = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut data)).ok()?;
            let bytes = std::slice::from_raw_parts_mut(data.cast::<u8>(), 1024);
            for c in 0..W {
                bytes[c * 4..c * 4 + 4].copy_from_slice(&[(c * 4) as u8, 0, 0, 255]);
                bytes[512 + c * 4..512 + c * 4 + 4].copy_from_slice(&(0.05 / z(c)).to_le_bytes());
            }
            upload.Unmap(0, None);
            let placed = |resource: &ID3D12Resource, offset: u64, format: DXGI_FORMAT| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(resource),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: offset,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: W as u32, Height: 1, Depth: 1, RowPitch: 256 },
                    },
                },
            };
            let whole = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.CopyTextureRegion(&whole(&picture), 0, 0, 0, &placed(&upload, 0, DXGI_FORMAT_R8G8B8A8_UNORM), None);
            if title.is_none() {
                list.CopyTextureRegion(&whole(&depth), 0, 0, 0, &placed(&upload, 512, DXGI_FORMAT_R32_FLOAT), None);
            }
            list.ResourceBarrier(&[
                crate::host::transition(&picture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON),
                crate::host::transition(&depth, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON),
            ]);
            let rtvs: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
                .ok()?;
            let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&target, None, rtv);
            let mut colour = Colour::new(&device).ok()?;
            let pipeline = colour.pipeline(&device, DXGI_FORMAT_R8G8B8A8_UNORM).expect("the colour pipeline");
            let frame = DepthFrame { texture: depth.clone(), render: [W as u32, 1], near: 0.05, far: f32::INFINITY, inverted: true };
            let inputs = PassInputs { picture: &picture, picture_format: DXGI_FORMAT_R8G8B8A8_UNORM, bare: None, depth: Some(&frame), fill: None };
            let look = PassLook { tone: [0.0, 1.0, 1.0, 1.0], srgb_target: false, hud_flat: true, steps, search, closest, view_depth: false };
            record_colour(&device, &list, &colour, &pipeline, 0, &inputs, rtv, 1, &[Eye { x: 0, width: W as u32, shift }], look);
            list.ResourceBarrier(&[crate::host::transition(&target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&placed(&readback, 0, DXGI_FORMAT_R8G8B8A8_UNORM), 0, 0, 0, &whole(&target), None);
            list.Close().ok()?;
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().ok()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            queue.Signal(&fence, 1).ok()?;
            wait_fence(&fence, 1);
            assert!(device.GetDeviceRemovedReason().is_ok(), "the card was lost");
            readback.Map(0, None, Some(&mut data)).ok()?;
            let px = std::slice::from_raw_parts(data.cast::<u8>(), W * 4);
            let reds = (0..W).map(|c| px[c * 4]).collect();
            readback.Unmap(0, None);
            Some(reds)
        }
    }

    #[test]
    fn the_stereo_pass_moves_near_and_far_apart() {
        // Far (a million metres) moves 4 pixels right; a block at 1 m,
        // columns 28 to 35, moves 4 left: shift = a - b / z with a = 4 px
        // and b = 8 px·m.
        let z = |c: usize| if (28..36).contains(&c) { 1.0 } else { 1.0e6 };
        let Some(reds) = stereo_on_the_card(&z, [4.0 / 64.0, 8.0 / 64.0], true) else { return };
        eprintln!("stereo pass ran on the card: {reds:?}");
        let col = |out: usize| i32::from(reds[out]) / 4;
        // Background: column 6 shown at 10, 36 at 40.
        assert_eq!(col(10), 6, "{reds:?}");
        assert_eq!(col(40), 36, "{reds:?}");
        // The near block: columns 28..35 shown at 24..31, over the
        // background that lands there too (20..27 at 24..31).
        assert_eq!(col(24), 28, "{reds:?}");
        assert_eq!(col(31), 35, "{reds:?}");
        // Behind the block's right edge the background it hid is gone:
        // 32..35 are filled from the background, never from the block.
        for out in 32..40 {
            assert!(!(28..36).contains(&col(out)), "column {out}: {reds:?}");
        }
        // No shift: the picture as it is.
        let reds = stereo_on_the_card(&z, [0.0, 0.0], true).expect("as above");
        assert!((0..64).all(|c| i32::from(reds[c]) / 4 == c as i32), "{reds:?}");
    }

    #[test]
    fn the_fast_stereo_pass_moves_near_and_far_apart() {
        let z = |c: usize| if (28..36).contains(&c) { 1.0 } else { 1.0e6 };
        let Some(reds) = stereo_on_the_card(&z, [4.0 / 64.0, 8.0 / 64.0], false) else { return };
        eprintln!("fast stereo pass: {reds:?}");
        let col = |out: usize| i32::from(reds[out]) / 4;
        // Away from the block: the background 4 right; inside it: the
        // block 4 left.
        assert_eq!(col(10), 6, "{reds:?}");
        assert_eq!(col(50), 46, "{reds:?}");
        assert_eq!(col(27), 31, "{reds:?}");
        // Around its edges the picture stretches: in order, never from the
        // far end of the row.
        for w in reds[16..48].windows(2) {
            assert!(w[1] + 8 >= w[0], "{reds:?}");
        }
        let reds = stereo_on_the_card(&z, [0.0, 0.0], false).expect("as above");
        assert!((0..64).all(|c| i32::from(reds[c]) / 4 == c as i32), "{reds:?}");
    }

    #[test]
    fn the_stereo_pass_keeps_a_slope_whole() {
        // Depth from 2 m to 18 m across the strip, like the ground: the
        // picture is stretched and squeezed but keeps its order, with no
        // tears or doubled columns.
        let z = |c: usize| 2.0 + c as f32 * 0.25;
        for search in [true, false] {
            let Some(reds) = stereo_on_the_card(&z, [3.0 / 64.0, 4.0 / 64.0], search) else { return };
            eprintln!("slope (search {search}): {reds:?}");
            let cols: Vec<i32> = reds.iter().map(|r| i32::from(*r) / 4).collect();
            for w in cols[1..60].windows(2) {
                assert!(w[1] >= w[0] && w[1] - w[0] <= 2, "{cols:?}");
            }
        }
    }

    #[test]
    fn parses_the_stereo_settings() {
        let s = parse("stereo = on
ipd = 0.07
depth = 1.5
hud = warp
steps = 48
");
        assert_eq!((s.stereo, s.ipd, s.depth, s.hud_flat, s.steps), (1, 0.07, 1.5, false, 48));
        assert_eq!(parse("stereo = swap").stereo, -1);
        let d = parse("");
        assert_eq!((d.stereo, d.hud_flat, d.steps, d.search), (0, true, 16, false));
        let m = parse("method = search\nclosest = 1.5");
        assert_eq!((m.search, m.closest), (true, 1.5));
    }

    #[test]
    fn the_stereo_pass_reads_the_game_s_depth_formats() {
        // The game's depth is R32G8X24 (typeless, depth and stencil): cleared
        // to 1 m everywhere, everything moves 4 left (a 4, b 8); read as
        // nothing (far), it would move 4 right.
        let z = |_: usize| 1.0;
        for (format, view) in [
            (DXGI_FORMAT_R32G8X24_TYPELESS, DXGI_FORMAT_D32_FLOAT_S8X24_UINT),
            (DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_FORMAT_D32_FLOAT_S8X24_UINT),
            (DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_D32_FLOAT),
            (DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_D32_FLOAT),
            (DXGI_FORMAT_R24G8_TYPELESS, DXGI_FORMAT_D24_UNORM_S8_UINT),
        ] {
            for search in [false, true] {
                let Some(reds) = stereo_on_the_card_with(&z, [4.0 / 64.0, 8.0 / 64.0], search, Some((format, view)), 0.2, 32) else { return };
                eprintln!("format {} search {search}: {reds:?}", format.0);
                assert_eq!(i32::from(reds[20]) / 4, 24, "format {}: {reds:?}", format.0);
            }
        }
    }

    #[test]
    fn dumps_the_picture_and_a_game_style_depth() {
        // SAFETY: plain creation and recording on our own objects.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            if windows::Win32::Graphics::Direct3D12::D3D12CreateDevice(
                None,
                windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0,
                &mut device,
            )
            .is_err()
            {
                return;
            }
            let device = device.unwrap();
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
            let make = |format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES, w: u64, h: u32| {
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: w,
                    Height: h,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: flags,
                    ..Default::default()
                };
                let mut t: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut t).unwrap();
                t.unwrap()
            };
            let picture = make(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_SOURCE, 40, 10);
            let title = make(DXGI_FORMAT_R32G8X24_TYPELESS, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_STATE_DEPTH_WRITE, 40, 12);
            let ours = make(DXGI_FORMAT_R32G8X24_TYPELESS, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, 40, 12);
            assert_eq!(depth_copy_desc(title.GetDesc()).Format, ours.GetDesc().Format);
            let dsvs: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
                .unwrap();
            let dsv = dsvs.GetCPUDescriptorHandleForHeapStart();
            let view = D3D12_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D32_FLOAT_S8X24_UINT, ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
            device.CreateDepthStencilView(&title, Some(&view), dsv);
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            // 2 m, reversed infinite depth, near 0.05.
            list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 0.025, 0, None);
            list.ResourceBarrier(&[crate::host::transition(&title, D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyResource(&ours, &title);
            list.ResourceBarrier(&[crate::host::transition(&ours, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
            let frame = DepthFrame { texture: ours, render: [32, 8], near: 0.05, far: f32::INFINITY, inverted: true };
            let dir = std::env::temp_dir().join("larp-vr-dump-test");
            std::fs::create_dir_all(&dir).unwrap();
            let said = dump_pictures(&device, &queue, Some(&picture), Some(&frame), &dir, 1).expect("dumped");
            eprintln!("{said}");
            assert!(said.contains("median 2.00"), "{said}");
            let pgm = std::fs::read(dir.join("depth-dump-1.pgm")).unwrap();
            assert!(pgm.starts_with(b"P5
32 8
255
"));
            assert_eq!(pgm.len(), 12 + 32 * 8);
            // 1 / 2 m of white.
            assert_eq!(*pgm.last().unwrap(), 127);
            let ppm = std::fs::read(dir.join("stereo-dump-1.ppm")).unwrap();
            assert!(ppm.starts_with(b"P6
40 10
255
"));
            assert_eq!(ppm.len(), 13 + 40 * 10 * 3);
        }
    }

    #[test]
    fn the_game_s_numbers_shift_a_far_wall_the_right_way() {
        // The game's numbers ten times over (the strip is 64 wide): a far
        // wall at 9 m, the right eye: shift a - b / 9 = +3.9 pixels.
        let z = |_: usize| 9.0;
        let (a, b) = (0.084, 0.21);
        for search in [false, true] {
            for title in [None, Some((DXGI_FORMAT_R32G8X24_TYPELESS, DXGI_FORMAT_D32_FLOAT_S8X24_UINT))] {
                let Some(reds) = stereo_on_the_card_with(&z, [a, b], search, title, 0.5, 16) else { return };
                eprintln!("search {search} title {}: {reds:?}", title.is_some());
                let got = i32::from(reds[30]) / 4;
                assert!((25..=27).contains(&got), "search {search}, title {}: column 30 shows {got}: {reds:?}", title.is_some());
            }
        }
    }

    #[test]
    fn the_left_eye_moves_near_and_far_the_other_way() {
        // The left eye: shift -(a - b / z). Far moves 4 left, a block at
        // 1 m (columns 28..35) 4 right.
        let z = |c: usize| if (28..36).contains(&c) { 1.0 } else { 1.0e6 };
        for search in [false, true] {
            let Some(reds) = stereo_on_the_card(&z, [-4.0 / 64.0, -8.0 / 64.0], search) else { return };
            eprintln!("left eye (search {search}): {reds:?}");
            let col = |out: usize| i32::from(reds[out]) / 4;
            assert_eq!(col(10), 14, "search {search}: {reds:?}");
            assert_eq!(col(50), 54, "search {search}: {reds:?}");
            assert_eq!(col(36), 32, "search {search}: {reds:?}");
        }
        // The game's numbers ten times over, a wall at 9 m: -3.9 pixels.
        let wall = |_: usize| 9.0;
        for search in [false, true] {
            let title = Some((DXGI_FORMAT_R32G8X24_TYPELESS, DXGI_FORMAT_D32_FLOAT_S8X24_UINT));
            let Some(reds) = stereo_on_the_card_with(&wall, [-0.084, -0.21], search, title, 0.5, 16) else { return };
            let got = i32::from(reds[30]) / 4;
            assert!((33..=35).contains(&got), "search {search}: column 30 shows {got}: {reds:?}");
        }
    }

    #[test]
    fn eye_shift_is_zero_at_the_screen() {
        let [a, b] = eye_shift(0.032, 2.5, 3.8);
        assert!((a - b / 2.5).abs() < 1e-6);
        assert!(a > 0.0);
    }

    fn near(a: [u8; 4], b: [u8; 3]) -> bool {
        (0..3).all(|i| (i32::from(a[i]) - i32::from(b[i])).abs() <= 2)
    }

    #[test]
    fn the_colour_pass_keeps_the_picture_at_its_defaults() {
        // 0.25, 0.5, 0.75 stored as 64, 128, 191: an sRGB target stores the
        // same bytes (decoded by the shader, encoded by the target), and so
        // does a plain one.
        let Some(px) = colour_pass_on_the_card(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, [0.0, 1.0, 1.0, 1.0]) else { return };
        eprintln!("colour pass ran on the card: {px:?}");
        assert!(near(px, [64, 128, 191]), "{px:?}");
        let px = colour_pass_on_the_card(DXGI_FORMAT_R8G8B8A8_UNORM, [0.0, 1.0, 1.0, 1.0]).expect("as above");
        assert!(near(px, [64, 128, 191]), "{px:?}");
    }

    #[test]
    fn the_colour_pass_applies_its_controls() {
        // No saturation: the luma 0.4652 everywhere (119).
        let Some(px) = colour_pass_on_the_card(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, [0.0, 1.0, 0.0, 1.0]) else { return };
        assert!(near(px, [119, 119, 119]), "{px:?}");
        // Contrast 2 about mid grey: 0, 0.5, 1.0.
        let px = colour_pass_on_the_card(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, [0.0, 2.0, 1.0, 1.0]).expect("as above");
        assert!(near(px, [0, 128, 255]), "{px:?}");
        // Brightness -0.25: 0, 0.25, 0.5.
        let px = colour_pass_on_the_card(DXGI_FORMAT_R8G8B8A8_UNORM, [-0.25, 1.0, 1.0, 1.0]).expect("as above");
        assert!(near(px, [0, 64, 128]), "{px:?}");
    }

    #[test]
    fn scaled_sizes_keep_a_floor() {
        assert_eq!(scaled_size((3840, 2160), 0.5), (1920, 1080));
        assert_eq!(scaled_size((3840, 2160), 0.1), (960, 540));
        assert_eq!(scaled_size((20, 20), 0.25), (16, 16));
    }

    #[test]
    fn picks_gamma_formats_first_when_asked() {
        assert_eq!(swapchain_formats(DXGI_FORMAT_R8G8B8A8_UNORM, true)[0], DXGI_FORMAT_R8G8B8A8_UNORM_SRGB);
        assert_eq!(swapchain_formats(DXGI_FORMAT_R8G8B8A8_UNORM, false)[0], DXGI_FORMAT_R8G8B8A8_UNORM);
        assert_eq!(swapchain_formats(DXGI_FORMAT_R10G10B10A2_UNORM, true), vec![DXGI_FORMAT_R10G10B10A2_UNORM]);
    }
}
