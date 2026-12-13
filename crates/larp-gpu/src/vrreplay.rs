//! Leonida VR: the identity replay (`replay = <n>` in `vr.txt`, change the
//! value). Step C2 of the frame replay route (`docs/research/route-c-replay.md`
//! in Leonida VR): the game's world is to be drawn a second time per frame
//! for the other eye by running the frame's command lists again. This first
//! step runs one frame's lists again *unchanged* and reports whether the
//! card survives it and how long it took, so the idea is tested before any
//! camera is moved.
//!
//! What it does, once per change of the value:
//! 1. At the next present it starts collecting: every submission of the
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
//! Only submissions to one queue are replayed; a frame that used another
//! queue before its upscaler is not replayed (said in the log).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, D3D12_FENCE_FLAG_NONE};
use windows::core::Interface;

/// 0 off, 1 armed (waiting for a present), 2 collecting the frame.
static PHASE: AtomicU8 = AtomicU8::new(0);
/// Recyclings are held back (from the start of collecting to the replay's end).
static HOLDING: AtomicBool = AtomicBool::new(false);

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

/// The upscaler's lists of late frames (their `ID3D12CommandList` pointers).
static UPSCALER: Mutex<[usize; 8]> = Mutex::new([0; 8]);
static UPSCALER_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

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
    let i = UPSCALER_AT.fetch_add(1, Ordering::Relaxed) % 8;
    UPSCALER.lock().unwrap_or_else(|e| e.into_inner())[i] = k;
}

fn is_upscaler(lists: &[Option<ID3D12CommandList>]) -> bool {
    let known = *UPSCALER.lock().unwrap_or_else(|e| e.into_inner());
    lists.iter().flatten().any(|l| {
        let k = l.as_raw() as usize;
        k != 0 && known.contains(&k)
    })
}

/// `crate::list::recycle`: while a replay is pending the recycling is held
/// back (true: taken); it runs once the replay is over.
pub(crate) fn defer(lists: Vec<crate::list::Detached>, ran: &[usize]) -> Result<(), Vec<crate::list::Detached>> {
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
        1 => {
            {
                let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
                s.0.sends.clear();
                s.0.began = Some(Instant::now());
            }
            HOLDING.store(true, Ordering::Release);
            PHASE.store(2, Ordering::Release);
        }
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
    if PHASE.load(Ordering::Relaxed) != 2 {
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
    if other_queue || all.is_empty() || queue >= queues.len() {
        drop(s);
        release();
        tracing::warn!(
            "VR REPLAY {number}: not replayed ({}); {} submissions before the upscaler",
            if other_queue { "the frame used another queue before its upscaler" } else { "nothing before the upscaler" },
            sends.len()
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
    st.fenced += 1;
    let value = st.fenced;
    drop(s);
    let target = &queues[queue];
    let began = Instant::now();
    // SAFETY: closed lists the queue has run already (kept from recycling
    // by the hold), our queue and fence.
    unsafe { crate::residency::execute(target, &all) };
    let signalled = unsafe { target.Signal(&fence, value) }.is_ok();
    let mut done = false;
    let mut removed = false;
    if signalled {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            // SAFETY: a plain query (u64::MAX once the device is removed).
            let v = unsafe { fence.GetCompletedValue() };
            if v == u64::MAX {
                removed = true;
                break;
            }
            if v >= value {
                done = true;
                break;
            }
            if Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
    }
    let ms = began.elapsed().as_secs_f64() * 1000.0;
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
            "VR REPLAY {number}: OK, the frame's world ran a second time: {} submissions ({} lists) before the upscaler, {:.2} ms on the card (waited for), {:.1} ms into the frame; device fine",
            sends.len(),
            all.len(),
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
