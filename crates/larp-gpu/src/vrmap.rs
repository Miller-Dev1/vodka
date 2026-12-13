//! Leonida VR: the frame map (`map = <n>` in `vr.txt`, change the value).
//!
//! Read-only. Writes, for one frame of the title, every submission of the
//! title's lists to the host queues, in order, with what is known of each:
//! the host queue, how many host lists, how many draws and dispatches were
//! recorded into them, how many of those read a per-view block (the
//! camera the world is drawn with, `crate::camfind::is_view_block`) and
//! how many distinct blocks, and whether the upscaler's dispatch is in it.
//! The runner's own submissions (uploads, copies, read-backs) are counted
//! per queue beside them. It is what the frame replay route (two eyes
//! drawn by the game: the frame's world passes run a second time with the
//! other eye's per-view block) needs to know first: which submissions
//! draw the world, which queue they go to, and where the upscaler stands.
//!
//! How: armed by the settings thread ([`arm`]), it waits for a present,
//! then counts the binds of every host list (`crate::draw` `State::bind`,
//! [`bound`]) until the present after next; the submissions between those
//! two presents ([`sent`], from `Host::send_lists` / `send_groups`) are the
//! frame. A host list's binds are counted whenever it is recorded (the
//! runner records lists on threads of its own, often before the present
//! of the frame before), so counting starts one present early.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// 0 off, 1 armed (waiting for a present), 2 counting binds, 3 counting
/// binds and taking the frame's submissions.
static PHASE: AtomicU8 = AtomicU8::new(0);
/// Whether binds are counted (phases 2 and 3): one load on the draw path.
static COUNTING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct ListCount {
    graphics: u32,
    compute: u32,
    view_binds: u32,
    views: HashSet<u64>,
}

struct Sent {
    at_ms: f64,
    queue: &'static str,
    lists: usize,
    graphics: u32,
    compute: u32,
    view_binds: u32,
    views: usize,
    upscaler: bool,
    unknown_lists: usize,
}

/// One camera the frame draws with: the per-view blocks whose rotation,
/// position and projection agree (to about a millimetre).
struct Camera {
    binds: u32,
    blocks: HashSet<u64>,
    /// In a buffer the GPU owns (`crate::regions::touches_taken`): a change
    /// to it must be made on the card's copy, not in title memory.
    taken: u32,
    sample: [f32; 120],
}

#[derive(Default)]
struct State {
    cameras: HashMap<u64, Camera>,
    number: u32,
    lists: HashMap<usize, ListCount>,
    upscaler_lists: HashSet<usize>,
    sends: Vec<Sent>,
    runner_sends: HashMap<usize, (u32, u32)>,
    title_queues: HashMap<usize, &'static str>,
    frame_began: Option<Instant>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

fn held() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether binds are being counted (checked on every bind).
#[inline]
pub(crate) fn counting() -> bool {
    COUNTING.load(Ordering::Relaxed)
}

/// From the settings thread: map the next frame (map `number`).
pub(crate) fn arm(number: u32) {
    if PHASE.load(Ordering::Acquire) != 0 {
        tracing::warn!("VR MAP: map {number} asked while one is running; ignored");
        return;
    }
    {
        let mut s = held();
        *s = State { number, ..State::default() };
    }
    PHASE.store(1, Ordering::Release);
    tracing::warn!("VR MAP: map {number} armed; it is written after the next two presents");
}

/// A key for a host list: its `ID3D12CommandList` pointer, as the
/// submission names it.
fn key(list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList) -> usize {
    use windows::core::Interface;
    list.cast::<windows::Win32::Graphics::Direct3D12::ID3D12CommandList>()
        .map(|l| l.as_raw() as usize)
        .unwrap_or(list.as_raw() as usize)
}

/// A draw or dispatch is bound on `list` (`crate::draw` `State::bind`),
/// with the constant views its stages read through their tables
/// (`views`: address and size of each).
pub(crate) fn bound(list: &crate::host::HostList, compute: bool, views: &[(u64, u32)]) {
    let k = key(&list.list);
    let mut blocks = Vec::new();
    let mut seen = Vec::new();
    for &(address, size) in views {
        if size < 0x1E0 {
            continue;
        }
        let mut bytes = [0u8; 0x1E0];
        // `read_title`: blocks inside buffers the GPU owns are read too,
        // without the stale-read report (a map only classifies them).
        if crate::host::read_title(address as *const u8, &mut bytes) && crate::camfind::is_view_block(&bytes) {
            blocks.push(address);
            let taken = crate::regions::touches_taken(address as usize, bytes.len());
            seen.push((camera_key(&bytes), address, taken, floats(&bytes)));
        }
    }
    let mut s = held();
    for (k, address, taken, sample) in seen {
        let c = s.cameras.entry(k).or_insert_with(|| Camera { binds: 0, blocks: HashSet::new(), taken: 0, sample });
        c.binds += 1;
        c.blocks.insert(address);
        c.taken += u32::from(taken);
    }
    let c = s.lists.entry(k).or_default();
    if compute {
        c.compute += 1;
    } else {
        c.graphics += 1;
    }
    if !blocks.is_empty() {
        c.view_binds += 1;
        c.views.extend(blocks);
    }
}

fn floats(bytes: &[u8]) -> [f32; 120] {
    let mut out = [0.0f32; 120];
    for (i, v) in out.iter_mut().enumerate() {
        *v = f32::from_le_bytes([bytes[4 * i], bytes[4 * i + 1], bytes[4 * i + 2], bytes[4 * i + 3]]);
    }
    out
}

/// The camera of a per-view block: its rotation (+0x80), position about
/// its tile (+0xD0) and projection (+0x40), rounded.
fn camera_key(bytes: &[u8]) -> u64 {
    let f = floats(bytes);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for i in (0x40 / 4..0x80 / 4).chain(0x80 / 4..0xB0 / 4).chain(0xD0 / 4..0xDC / 4) {
        let q = (f[i] * 1000.0).round() as i64;
        h = (h ^ q as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// The upscaler's dispatch was recorded on `list` (`crate::vr::dispatched`).
pub(crate) fn upscaler(list: &crate::host::HostList) {
    if counting() {
        let k = key(&list.list);
        held().upscaler_lists.insert(k);
    }
}

/// The title's lists go to host queue `queue` (`Host::send_lists`,
/// `Host::send_groups`).
pub(crate) fn sent(queue: usize, raw_queue: usize, lists: &[Option<windows::Win32::Graphics::Direct3D12::ID3D12CommandList>]) {
    if PHASE.load(Ordering::Relaxed) != 3 {
        return;
    }
    use windows::core::Interface;
    let name = crate::queues::name(queue);
    let mut s = held();
    s.title_queues.insert(raw_queue, name);
    let at_ms = s.frame_began.map(|t| t.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0);
    let mut send = Sent {
        at_ms,
        queue: name,
        lists: lists.len(),
        graphics: 0,
        compute: 0,
        view_binds: 0,
        views: 0,
        upscaler: false,
        unknown_lists: 0,
    };
    let mut views = HashSet::new();
    for l in lists.iter().flatten() {
        let k = l.as_raw() as usize;
        send.upscaler |= s.upscaler_lists.contains(&k);
        match s.lists.get(&k) {
            Some(c) => {
                send.graphics += c.graphics;
                send.compute += c.compute;
                send.view_binds += c.view_binds;
                views.extend(c.views.iter().copied());
            }
            None => send.unknown_lists += 1,
        }
    }
    send.views = views.len();
    s.sends.push(send);
}

/// Any submission to a host queue (`crate::residency::execute`): the
/// runner's own are those [`sent`] did not see.
pub(crate) fn executed(raw_queue: usize, lists: usize) {
    if PHASE.load(Ordering::Relaxed) != 3 {
        return;
    }
    let mut s = held();
    let e = s.runner_sends.entry(raw_queue).or_default();
    e.0 += 1;
    e.1 += lists as u32;
}

/// At each present of the title (`crate::vr::presented`).
pub(crate) fn presented() {
    match PHASE.load(Ordering::Acquire) {
        1 => {
            COUNTING.store(true, Ordering::Relaxed);
            PHASE.store(2, Ordering::Release);
        }
        2 => {
            held().frame_began = Some(Instant::now());
            PHASE.store(3, Ordering::Release);
        }
        3 => {
            COUNTING.store(false, Ordering::Relaxed);
            PHASE.store(0, Ordering::Release);
            let s = std::mem::take(&mut *held());
            report(&s);
        }
        _ => {}
    }
}

fn report(s: &State) {
    let total_ms = s.frame_began.map(|t| t.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0);
    tracing::warn!(
        "VR MAP {}: one frame, {} title submissions over {:.1} ms (present to present); per submission: time from the frame's start, host queue, host lists, graphics binds, compute binds, binds reading a per-view block (distinct blocks), upscaler",
        s.number,
        s.sends.len(),
        total_ms
    );
    let upscaler_at = s.sends.iter().position(|x| x.upscaler);
    for (i, x) in s.sends.iter().enumerate() {
        let side = match upscaler_at {
            Some(u) if i < u => "before",
            Some(u) if i == u => "UPSCALER",
            Some(_) => "after",
            None => "-",
        };
        tracing::warn!(
            "VR MAP {}: #{i:03} +{:7.2} ms {:<8} lists {:3} gfx {:5} cs {:5} view {:5} ({} blocks) {side}{}",
            s.number,
            x.at_ms,
            x.queue,
            x.lists,
            x.graphics,
            x.compute,
            x.view_binds,
            x.views,
            if x.unknown_lists > 0 { format!(" [{} lists without counts]", x.unknown_lists) } else { String::new() }
        );
    }
    let n = s.sends.len();
    let (before, after) = match upscaler_at {
        Some(u) => (&s.sends[..u + 1], &s.sends[u + 1..]),
        None => (&s.sends[..], &s.sends[n..]),
    };
    let totals = |part: &[Sent]| -> (u32, u32, u32) {
        part.iter().fold((0, 0, 0), |t, x| (t.0 + x.graphics, t.1 + x.compute, t.2 + x.view_binds))
    };
    let (bg, bc, bv) = totals(before);
    let (ag, ac, av) = totals(after);
    tracing::warn!(
        "VR MAP {}: up to and with the upscaler: {} submissions, {bg} graphics + {bc} compute binds, {bv} reading a per-view block; after it: {} submissions, {ag} + {ac} binds, {av} reading a per-view block; upscaler found: {}",
        s.number,
        before.len(),
        after.len(),
        upscaler_at.is_some()
    );
    let mut cams: Vec<&Camera> = s.cameras.values().collect();
    cams.sort_by(|a, b| b.binds.cmp(&a.binds));
    tracing::warn!(
        "VR MAP {}: {} distinct cameras (per-view blocks grouped by rotation, position and projection); by binds:",
        s.number,
        cams.len()
    );
    for (i, c) in cams.iter().take(16).enumerate() {
        let f = &c.sample;
        // Projection at +0x40 (row vectors): perspective has [2][3] = +-1
        // and [3][3] = 0; orthographic [3][3] = 1.
        let p = |r: usize, k: usize| f[0x40 / 4 + 4 * r + k];
        let ortho = (p(3, 3) - 1.0).abs() < 1e-3;
        let hfov = if ortho || p(0, 0) <= 0.0 { 0.0 } else { 2.0 * (1.0 / p(0, 0)).atan().to_degrees() };
        let vfov = if ortho || p(1, 1) <= 0.0 { 0.0 } else { 2.0 * (1.0 / p(1, 1)).atan().to_degrees() };
        let fwd = [f[0xA0 / 4], f[0xA0 / 4 + 1], f[0xA0 / 4 + 2]];
        let pos = [f[0xD0 / 4], f[0xD0 / 4 + 1], f[0xD0 / 4 + 2]];
        tracing::warn!(
            "VR MAP {}: camera {i:2}: binds {:5}, blocks {:3} ({} binds in GPU-owned buffers), {} fov {:.1}x{:.1} deg, axis 3 ({:.2}, {:.2}, {:.2}), position in tile ({:.2}, {:.2}, {:.2})",
            s.number,
            c.binds,
            c.blocks.len(),
            c.taken,
            if ortho { "orthographic" } else { "perspective" },
            hfov,
            vfov,
            fwd[0],
            fwd[1],
            fwd[2],
            pos[0],
            pos[1],
            pos[2]
        );
    }
    let mut all_views: HashSet<u64> = HashSet::new();
    for c in s.lists.values() {
        all_views.extend(c.views.iter().copied());
    }
    tracing::warn!(
        "VR MAP {}: distinct per-view blocks seen while counting: {} (one per camera the frame draws with: main view, shadows, reflections ...)",
        s.number,
        all_views.len()
    );
    for (raw, (sends, lists)) in &s.runner_sends {
        let name = s.title_queues.get(raw).copied().unwrap_or("other");
        tracing::warn!(
            "VR MAP {}: all submissions to queue {name} ({raw:#x}): {sends} ({lists} lists), the title's among them",
            s.number
        );
    }
}
