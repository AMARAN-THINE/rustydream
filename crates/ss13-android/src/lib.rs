//! What the app in `java/` calls (class `Native`). Texts go over as lists in bytes: for each its length (4 bytes, big endian)
//! and then UTF-8; Java's own way to hand over text spoils emoji.
pub mod game;
pub mod pages;
pub mod screen;

pub fn pack(list: &[String]) -> Vec<u8> {
    list.iter().flat_map(|s| (s.len() as u32).to_be_bytes().into_iter().chain(s.bytes())).collect()
}

pub fn unpack(mut b: &[u8]) -> Vec<String> {
    let mut out = vec![];
    while let Some((n, rest)) = b.split_first_chunk::<4>() {
        let n = (u32::from_be_bytes(*n) as usize).min(rest.len());
        out.push(String::from_utf8_lossy(&rest[..n]).into_owned());
        b = &rest[n..];
    }
    out
}

#[cfg(target_os = "android")]
mod native {
    use crate::game::{self, End, In, Ui};
    use crate::{pack, screen, unpack};
    use jni_sys::{jbyteArray, jclass, jobject, JNIEnv};
    use std::path::PathBuf;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::Mutex;
    use std::time::Duration;

    static TO_GAME: Mutex<Option<Sender<In>>> = Mutex::new(None);
    static TO_SCREEN: Mutex<Option<Receiver<Vec<String>>>> = Mutex::new(None);

    unsafe fn bytes(env: *mut JNIEnv, a: jbyteArray) -> Vec<u8> {
        if a.is_null() {
            return vec![];
        }
        let n = ((**env).GetArrayLength.unwrap())(env, a);
        let mut v = vec![0u8; n as usize];
        ((**env).GetByteArrayRegion.unwrap())(env, a, 0, n, v.as_mut_ptr().cast());
        v
    }

    unsafe fn array(env: *mut JNIEnv, v: &[u8]) -> jbyteArray {
        let a = ((**env).NewByteArray.unwrap())(env, v.len() as i32);
        if !a.is_null() {
            ((**env).SetByteArrayRegion.unwrap())(env, a, 0, v.len() as i32, v.as_ptr().cast());
        }
        a
    }

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(level: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
    }
    extern "C" {
        fn pipe(fds: *mut i32) -> i32;
        fn dup2(from: i32, to: i32) -> i32;
    }

    /// What we print, and what Rust says when something breaks, goes to the phone's log.
    fn log_stderr() {
        let mut fds = [0; 2];
        // SAFETY: plain calls of the C library; the reading end is ours alone.
        let from = unsafe {
            if pipe(fds.as_mut_ptr()) != 0 {
                return;
            }
            dup2(fds[1], 2);
            <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fds[0])
        };
        std::thread::spawn(move || {
            for line in std::io::BufRead::split(std::io::BufReader::new(from), b'\n').map_while(Result::ok) {
                if let Ok(line) = std::ffi::CString::new(line) {
                    unsafe { __android_log_write(4, c"RustyDream".as_ptr(), line.as_ptr()) };
                }
            }
        });
    }

    /// `[folder, server]`: play, on a thread of its own, until told to quit.
    #[no_mangle]
    pub unsafe extern "system" fn Java_org_rustydream_app_Native_start(env: *mut JNIEnv, _: jclass, args: jbyteArray) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(log_stderr);
        let args = unpack(&bytes(env, args));
        let [dir, server] = &args[..] else { return };
        let (dir, server) = (PathBuf::from(dir), server.clone());
        std::env::set_var("SS13_FONTS", dir.join("fonts"));
        let (tx, rx) = channel();
        let (out, screen) = channel();
        *TO_GAME.lock().unwrap() = Some(tx);
        *TO_SCREEN.lock().unwrap() = Some(screen);
        std::thread::spawn(move || {
            let ui = Ui(out);
            let mut lost = 0;
            loop {
                let _ = ui.0.send(vec!["reset".into()]);
                let began = std::time::Instant::now();
                let end = game::play(&dir, &server, &rx, &ui);
                if began.elapsed() > Duration::from_secs(60) {
                    lost = 0;
                }
                let over = |why: String| drop(ui.0.send(vec!["over".into(), why]));
                match end {
                    End::Again => {}
                    End::Lost if lost < 5 => {
                        lost += 1;
                        let _ = ui.0.send(vec!["status".into(), "The connection was lost. Joining again in 5 seconds.".into()]);
                        std::thread::sleep(Duration::from_secs(5));
                    }
                    End::Lost => return over("The connection was lost, again and again.".into()),
                    End::Refused(why) => return over(why),
                    End::NoServer(why) => return over(format!("No server on {server}: {why}")),
                    End::Quit => return over(String::new()),
                }
            }
        });
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_org_rustydream_app_Native_send(env: *mut JNIEnv, _: jclass, message: jbyteArray) {
        let m = unpack(&bytes(env, message));
        if let Some(t) = &*TO_GAME.lock().unwrap() {
            let _ = t.send(In::Say(m));
        }
    }

    /// The next message for the screen; null after a second without one.
    #[no_mangle]
    pub unsafe extern "system" fn Java_org_rustydream_app_Native_poll(env: *mut JNIEnv, _: jclass) -> jbyteArray {
        let m = TO_SCREEN.lock().unwrap().as_ref().and_then(|r| r.recv_timeout(Duration::from_secs(1)).ok());
        m.map_or(std::ptr::null_mut(), |m| array(env, &pack(&m)))
    }

    /// `[pane, address]`: a page wants this. Its type, a zero, and the file; null if there is none.
    #[no_mangle]
    pub unsafe extern "system" fn Java_org_rustydream_app_Native_file(env: *mut JNIEnv, _: jclass, what: jbyteArray) -> jbyteArray {
        let what = unpack(&bytes(env, what));
        let [pane, url] = &what[..] else { return std::ptr::null_mut() };
        let (reply, answer) = channel();
        match &*TO_GAME.lock().unwrap() {
            Some(t) if t.send(In::File { pane: pane.clone(), url: url.clone(), reply }).is_ok() => {}
            _ => return std::ptr::null_mut(),
        }
        match answer.recv_timeout(Duration::from_secs(60)) {
            Ok(Some((data, kind))) => array(env, &[kind.as_bytes(), &[0], &data[..]].concat()),
            _ => std::ptr::null_mut(),
        }
    }

    #[no_mangle]
    pub unsafe extern "system" fn Java_org_rustydream_app_Native_surface(env: *mut JNIEnv, _: jclass, surface: jobject) {
        screen::set(env.cast(), surface.cast());
        if let Some(t) = &*TO_GAME.lock().unwrap() {
            let _ = t.send(In::Say(vec!["redraw".into()]));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lists_there_and_back() {
        let l = ["a", "", "üñ😀"].map(str::to_string).to_vec();
        assert_eq!(super::unpack(&super::pack(&l)), l);
        assert!(super::unpack(&[0, 0, 1]).is_empty() && super::unpack(&[0, 0, 0, 9, b'x']) == ["x"]);
    }
}
