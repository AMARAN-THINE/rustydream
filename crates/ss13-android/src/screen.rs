//! The surface the map is on. We give pictures of the map's own size; the phone's display hardware makes them larger.
#[cfg(target_os = "android")]
mod android {
    use std::ffi::c_void;
    use std::sync::Mutex;

    #[repr(C)]
    struct Buffer {
        width: i32,
        height: i32,
        stride: i32,
        format: i32,
        bits: *mut c_void,
        reserved: [u32; 6],
    }

    #[link(name = "android")]
    extern "C" {
        fn ANativeWindow_fromSurface(env: *mut c_void, surface: *mut c_void) -> *mut c_void;
        fn ANativeWindow_release(window: *mut c_void);
        fn ANativeWindow_setBuffersGeometry(window: *mut c_void, w: i32, h: i32, format: i32) -> i32;
        fn ANativeWindow_lock(window: *mut c_void, out: *mut Buffer, dirty: *mut c_void) -> i32;
        fn ANativeWindow_unlockAndPost(window: *mut c_void) -> i32;
    }
    /// Red, green, blue and a byte that does not count.
    const RGBX: i32 = 2;

    struct Window(*mut c_void, (u32, u32));
    // SAFETY: an ANativeWindow may be used from any thread; the lock lets one at a time.
    unsafe impl Send for Window {}
    static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

    /// # Safety
    /// `env` and `surface` are what Java passed; `surface` may be null: there is none any more.
    pub unsafe fn set(env: *mut c_void, surface: *mut c_void) {
        let mut w = WINDOW.lock().unwrap();
        if let Some(Window(old, _)) = w.take() {
            ANativeWindow_release(old);
        }
        if !surface.is_null() {
            let new = ANativeWindow_fromSurface(env, surface);
            *w = (!new.is_null()).then_some(Window(new, (0, 0)));
        }
    }

    pub fn there() -> bool {
        WINDOW.lock().unwrap().is_some()
    }

    pub fn put(picture: &[u8], w: u32, h: u32) {
        let mut window = WINDOW.lock().unwrap();
        let Some(Window(win, size)) = window.as_mut() else { return };
        // SAFETY: the window is held for as long as it is in WINDOW, and between lock and post the rows are ours.
        unsafe {
            if *size != (w, h) {
                ANativeWindow_setBuffersGeometry(*win, w as i32, h as i32, RGBX);
                *size = (w, h);
            }
            let mut b: Buffer = std::mem::zeroed();
            if ANativeWindow_lock(*win, &mut b, std::ptr::null_mut()) != 0 {
                return;
            }
            let row = (w as usize).min(b.width.max(0) as usize) * 4;
            for y in 0..(h as usize).min(b.height.max(0) as usize) {
                let to = (b.bits as *mut u8).add(y * b.stride as usize * 4);
                std::ptr::copy_nonoverlapping(picture[y * w as usize * 4..].as_ptr(), to, row);
            }
            ANativeWindow_unlockAndPost(*win);
        }
    }
}
#[cfg(target_os = "android")]
pub use android::*;

#[cfg(not(target_os = "android"))]
pub fn there() -> bool {
    false
}
#[cfg(not(target_os = "android"))]
pub fn put(_: &[u8], _: u32, _: u32) {}
