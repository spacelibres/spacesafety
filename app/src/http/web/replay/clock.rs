//! Stateless playback control, shared by the Wasm player and native tests.
#![cfg_attr(target_arch = "wasm32", no_std)]
#[cfg(target_arch = "wasm32")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn focus(index: i32, delta: i32, last: i32) -> i32 {
    index.saturating_add(delta).clamp(0, last.clamp(0, 49999))
}

#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn step(index: i32, delta: i32, last: i32) -> i32 {
    index.saturating_add(delta).clamp(0, last.clamp(0, 120))
}

fn choose(last: i32, base: i32, elapsed_ms: f64, time: impl Fn(i32) -> f64) -> i32 {
    let mut lo = step(base, 0, last);
    let mut hi = last.clamp(0, 120);
    let target = time(lo) + elapsed_ms.max(0.) * 120.;
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if time(mid) <= target {
            lo = mid
        } else {
            hi = mid - 1
        }
    }
    lo
}
#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn epoch(index: i32) -> f64;
}
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn tick(last: i32, base: i32, elapsed_ms: f64) -> i32 {
    choose(last, base, elapsed_ms, |index| unsafe { epoch(index) })
}
#[cfg(test)]
#[test]
fn stops_at_observed_samples() {
    let t = |i: i32| [0., 60000., 180000.][i as usize];
    assert_eq!(step(0, -1, 2), 0);
    assert_eq!(focus(49000, 1, 49999), 49001);
    assert_eq!(focus(49999, 1, 49999), 49999);
    assert_eq!(step(2, 1, 2), 2);
    assert_eq!(choose(2, 0, 499., t), 0);
    assert_eq!(choose(2, 0, 500., t), 1);
    assert_eq!(choose(2, 1, 999., t), 1);
    assert_eq!(choose(2, 1, 5000., t), 2);
}
