//! Leonida VR: the identity replay (`replay = <n>` in `vr.txt`, change the
//! value). Step C2 of the frame replay route (`docs/research/route-c-replay.md`
//! in Leonida VR): the game's world is to be drawn a second time per frame
//! for the other eye by running the frame's command lists again. This first
//! step runs one frame's lists again *unchanged* and reports whether the
//! card survives it and how long it took, so the idea is tested before any
//! camera is moved.
//!
//! What it does, once per change of the value:
//! 1. After the next upscaler submission it starts collecting: every submission of the
//!    title's lists to a host queue (`Host::send_lists` / `send_groups`,
//!    [`sent`]) is kept, its lists referenced, and every recycling of host
//!    lists (`crate::list::recycle`) is held back ([`defer`]), so the lists,
//!    their allocators, descriptor slots and upload memory stay as they were.
//! 2. When the submission that holds the upscaler's dispatch
//!    (`crate::vr::dispatched`, [`upscaler`]) has gone to its queue, the
//!    submissions collected before it (the frame's world: shadows, G-buffer,
//!    lighting) are sent to the same queue again, a fence is signalled behind
//!    them, and the submitting thread waits for it (at most two seconds).
//! 3. The held recyclings run, and one line says what happened.
//!
//! Nothing is changed in the replay, so the picture should not change (the
//! replay runs after the upscaler has read the frame, and the next frame
//! draws over it). What can go wrong is what the test is for: state the
//! frame's own GPU work changed (counters, history) is seen again by the
//! replay; a device removal here means the lists cannot simply be run again.
//! Lists of ours that went to the queues in between (the present's copies,
//! uploads) are not replayed, only counted in the line.
//! Only submissions to one queue are replayed; a frame that used another
//! queue before its upscaler is not replayed (said in the log).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, D3D12_FENCE_FLAG_NONE};
use windows::core::Interface;

/// 0 off, 1 armed (waiting for an upscaler submission), 2 collecting the
/// frame (everything sent between that upscaler and the next).
static PHASE: AtomicU8 = AtomicU8::new(0);
/// Recyclings are held back (from the start of collecting to the replay's end).
static HOLDING: AtomicBool = AtomicBool::new(false);
/// Presents seen while collecting (gives up after a few).
static PRESENTS: AtomicU8 = AtomicU8::new(0);

struct Com<T>(T);
// SAFETY: D3D12 objects are free-threaded; the detached host lists are
// moved between threads by the queue code already (`crate::queue`).
unsafe impl<T> Send for Com<T> {}

#[derive(Default)]
struct State {
    number: u32,
    /// The frame's submissions so far: host queue, lists.
    sends: Vec<(usize, Vec<Option<ID3D12CommandList>>)>,
    began: Option<Instant>,
    fence: Option<ID3D12Fence>,
    fenced: u64,
}

fn state() -> &'static Mutex<Com<State>> {
    static STATE: std::sync::OnceLock<Mutex<Com<State>>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| Mutex::new(Com(State::default())))
}

/// Recyclings held back while a replay is pending.
static DEFERRED: Mutex<Vec<Com<(Vec<crate::list::Detached>, Vec<usize>)>>> = Mutex::new(Vec::new());

/// Host lists the upscaler was recorded on and that have not been sent yet
/// (their `ID3D12CommandList` pointers). A key leaves when its submission is
/// seen or its list is recycled, so a reused list is never taken for the
/// upscaler's (the first test of 13 December matched stale pointers).
static UPSCALER: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Lists that went to the queues while collecting, other than the title's
/// sends: (graphics queue, all queues). Only the title's are replayed, so a
/// frame with work of ours in between on the graphics queue is not replayed.
static OTHER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static EXECUTED_ALL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static EXECUTED_GRAPHICS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static GRAPHICS_QUEUE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn key(list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList) -> usize {
    list.cast::<ID3D12CommandList>().map(|l| l.as_raw() as usize).unwrap_or(list.as_raw() as usize)
}

/// From the settings thread: replay the next frame (replay `number`).
pub(crate) fn arm(number: u32) {
    if PHASE.load(Ordering::Acquire) != 0 || HOLDING.load(Ordering::Acquire) {
        tracing::warn!("VR REPLAY: replay {number} asked while one is pending (or still on the card); ignored");
        return;
    }
    {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        s.0.number = number;
        s.0.sends.clear();
    }
    PHASE.store(1, Ordering::Release);
    tracing::warn!("VR REPLAY: replay {number} armed: the next frame's world is drawn a second time, unchanged");
}

/// The upscaler's dispatch was recorded on `list` (`crate::vr::dispatched`).
pub(crate) fn upscaler(list: &crate::host::HostList) {
    let k = key(&list.list);
    let mut known = UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
    if !known.contains(&k) {
        known.push(k);
    }
    // Never more than a few frames' worth; the oldest are stale.
    let n = known.len();
    if n > 16 {
        known.drain(..n - 16);
    }
}

/// Whether `lists` holds the upscaler's list; its key is used up.
fn is_upscaler(lists: &[Option<ID3D12CommandList>]) -> bool {
    let mut known = UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
    let mut hit = false;
    for l in lists.iter().flatten() {
        let k = l.as_raw() as usize;
        if let Some(i) = known.iter().position(|&x| x == k) {
            known.swap_remove(i);
            hit = true;
        }
    }
    hit
}

/// Any submission to a host queue (`crate::residency::execute`), the
/// replay's own and the title's sends included (those are taken off in
/// [`sent`]).
pub(crate) fn executed(queue: usize, lists: usize) {
    if PHASE.load(Ordering::Relaxed) != 2 {
        return;
    }
    EXECUTED_ALL.fetch_add(lists, Ordering::Relaxed);
    if queue == GRAPHICS_QUEUE.load(Ordering::Relaxed) {
        EXECUTED_GRAPHICS.fetch_add(lists, Ordering::Relaxed);
    }
}

/// `crate::list::recycle`: while a replay is pending the recycling is held
/// back (true: taken); it runs once the replay is over.
pub(crate) fn defer(lists: Vec<crate::list::Detached>, ran: &[usize]) -> Result<(), Vec<crate::list::Detached>> {
    // A recycled list is no longer the upscaler's, whatever it held.
    {
        let mut known = UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
        if !known.is_empty() {
            for l in &lists {
                let k = l.host_key();
                known.retain(|&x| x != k);
            }
        }
    }
    if !HOLDING.load(Ordering::Acquire) {
        return Err(lists);
    }
    let mut d = DEFERRED.lock().unwrap_or_else(|e| e.into_inner());
    // Checked again under the lock: `release` takes the lock to flush.
    if !HOLDING.load(Ordering::Acquire) {
        return Err(lists);
    }
    d.push(Com((lists, ran.to_vec())));
    Ok(())
}

/// Ends the hold and runs the held recyclings.
fn release() {
    let held = {
        let mut d = DEFERRED.lock().unwrap_or_else(|e| e.into_inner());
        HOLDING.store(false, Ordering::Release);
        std::mem::take(&mut *d)
    };
    let n = held.len();
    for Com((lists, ran)) in held {
        crate::list::recycle(lists, &ran);
    }
    if n > 0 {
        tracing::debug!("VR REPLAY: {n} held recyclings ran");
    }
}

/// At each present of the title (`crate::vr::presented`).
pub(crate) fn presented() {
    match PHASE.load(Ordering::Acquire) {
        2 if PRESENTS.fetch_add(1, Ordering::AcqRel) < 3 => {}
        2 => {
            // A whole frame went by without the upscaler (a loading screen,
            // a menu): nothing is replayed.
            let number = {
                let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
                s.0.sends.clear();
                s.0.number
            };
            PHASE.store(0, Ordering::Release);
            release();
            tracing::warn!("VR REPLAY {number}: no upscaler dispatch in the frame (not in the world?); nothing replayed");
        }
        _ => {}
    }
}

/// The title's lists went to host queue `queue` (`Host::send_lists`,
/// `Host::send_groups`), on `queues[queue]` of `device`.
pub(crate) fn sent(device: &ID3D12Device, queues: &[ID3D12CommandQueue], queue: usize, lists: &[Option<ID3D12CommandList>]) {
    let phase = PHASE.load(Ordering::Relaxed);
    if phase == 1 {
        // The frame before is through its upscaler: from here on, everything
        // sent up to the next upscaler is one whole frame (its shadows and
        // early passes included, which can be sent before the last present).
        if is_upscaler(lists) {
            {
                let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
                s.0.sends.clear();
                s.0.began = Some(Instant::now());
            }
            PRESENTS.store(0, Ordering::Release);
            OTHER.store(0, Ordering::Relaxed);
            EXECUTED_ALL.store(0, Ordering::Relaxed);
            EXECUTED_GRAPHICS.store(0, Ordering::Relaxed);
            if let Some(q) = queues.get(queue) {
                GRAPHICS_QUEUE.store(q.as_raw() as usize, Ordering::Relaxed);
            }
            HOLDING.store(true, Ordering::Release);
            PHASE.store(2, Ordering::Release);
        }
        return;
    }
    if phase != 2 {
        return;
    }
    if !is_upscaler(lists) {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        s.0.sends.push((queue, lists.to_vec()));
        return;
    }
    // The upscaler's submission is on its queue: replay what came before.
    PHASE.store(0, Ordering::Release);
    let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
    let st = &mut s.0;
    let number = st.number;
    let sends = std::mem::take(&mut st.sends);
    let since_ms = st.began.map(|t| t.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0);
    let other_queue = sends.iter().any(|(q, _)| *q != queue);
    let all: Vec<Option<ID3D12CommandList>> = sends.iter().flat_map(|(_, l)| l.iter().cloned()).collect();
    // Work of ours that went to the queues in between (uploads, copies,
    // preludes): the title's sends and this upscaler submission taken off.
    let title_lists = all.len() + lists.len();
    let graphics_other = EXECUTED_GRAPHICS.load(Ordering::Relaxed).saturating_sub(title_lists);
    let all_other = EXECUTED_ALL.load(Ordering::Relaxed).saturating_sub(title_lists);
    let presents = PRESENTS.load(Ordering::Relaxed);
    let why = if other_queue {
        Some("the frame used another queue before its upscaler")
    } else if all.is_empty() {
        Some("nothing between the two upscalers")
    } else if presents != 1 {
        Some("not exactly one present between the two upscalers, so not one whole frame")
    } else {
        None
    };
    if let Some(why) = why.filter(|_| queue < queues.len()).or(if queue >= queues.len() { Some("no such queue") } else { None }) {
        drop(s);
        release();
        tracing::warn!(
            "VR REPLAY {number}: skipped, nothing drawn again ({why}); {} submissions ({} lists), {presents} presents, {graphics_other} other graphics lists, {all_other} other lists in all (copy queue included)",
            sends.len(),
            all.len()
        );
        return;
    }
    if st.fence.is_none() {
        // SAFETY: our device; a new fence.
        st.fence = unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok();
    }
    let Some(fence) = st.fence.clone() else {
        drop(s);
        release();
        tracing::warn!("VR REPLAY {number}: no fence could be made; nothing replayed");
        return;
    };
    st.fenced += 2;
    let before = st.fenced - 1;
    let value = st.fenced;
    drop(s);
    let target = &queues[queue];
    let began = Instant::now();
    // A fence before the replay, so its own time on the card is measured
    // from when the queue reaches it, not from when it was sent (the frame's
    // own work and the upscaler are still ahead of it on the queue).
    // SAFETY: our queue and fence.
    let signalled_before = unsafe { target.Signal(&fence, before) }.is_ok();
    // SAFETY: closed lists the queue has run already (kept from recycling
    // by the hold), our queue and fence.
    unsafe { crate::residency::execute(target, &all) };
    let signalled = signalled_before && unsafe { target.Signal(&fence, value) }.is_ok();
    let mut done = false;
    let mut removed = false;
    let mut reached: Option<Instant> = None;
    if signalled {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            // SAFETY: a plain query (u64::MAX once the device is removed).
            let v = unsafe { fence.GetCompletedValue() };
            if v == u64::MAX {
                removed = true;
                break;
            }
            if reached.is_none() && v >= before {
                reached = Some(Instant::now());
            }
            if v >= value {
                done = true;
                break;
            }
            if Instant::now() > deadline {
                break;
            }
            // Not sleep: on Windows it rounds up to a millisecond or more.
            std::thread::yield_now();
        }
    }
    let ms = began.elapsed().as_secs_f64() * 1000.0;
    let own_ms = reached.map(|r| r.elapsed().as_secs_f64() * 1000.0);
    let queued_ms = reached.map(|r| (r - began).as_secs_f64() * 1000.0).unwrap_or(ms);
    // SAFETY: a plain query.
    let reason = unsafe { device.GetDeviceRemovedReason() };
    if done || removed || !signalled {
        release();
    } else {
        // Still on the card: the lists stay held until it is through them.
        let fence = Com(fence.clone());
        let _ = std::thread::Builder::new().name("larp vr replay wait".into()).spawn(move || {
            let fence = fence;
            let deadline = Instant::now() + Duration::from_secs(30);
            // SAFETY: a plain query.
            while unsafe { fence.0.GetCompletedValue() } < value && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            release();
        });
    }
    if removed || reason.is_err() {
        tracing::error!(
            "VR REPLAY {number}: the device was removed during the replay of {} submissions ({} lists): {reason:?}",
            sends.len(),
            all.len()
        );
    } else if done {
        tracing::warn!(
            "VR REPLAY {number}: OK, the frame's world ran a second time: {} submissions ({} lists) between two upscalers, {graphics_other} lists of ours on the graphics queue and {all_other} on all queues in between; the replay itself about {:.2} ms on the card (after {:.2} ms behind the frame's own work; {:.2} ms in all), collected over {:.1} ms; device fine",
            sends.len(),
            all.len(),
            own_ms.unwrap_or(ms),
            queued_ms,
            ms,
            since_ms
        );
    } else {
        tracing::warn!(
            "VR REPLAY {number}: the replay of {} submissions ({} lists) did not finish within {:.0} ms (signalled: {signalled})",
            sends.len(),
            all.len(),
            ms
        );
    }
}
