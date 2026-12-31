use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use term_stream::{Capability, Down, Exit, Hello, Size, Up, VERSION};

pub fn serve(
    argv: &[String],
    mut from_view: impl Read + Send + 'static,
    to_view: impl Write + Send + 'static,
) -> Result<(), String> {
    let to_view = Arc::new(Mutex::new(to_view));
    let send = |frame: &Down| -> Result<(), String> {
        let mut w = to_view
            .lock()
            .map_err(|_| "the view's writer is poisoned")?;
        term_stream::write(&mut *w, frame).map_err(|e| format!("the view: {e}"))
    };
    send(&Down::Hello(Hello {
        version: VERSION,
        capabilities: vec![Capability::Resize],
    }))?;
    let size = loop {
        match term_stream::read::<Up>(&mut from_view).map_err(|e| format!("the view: {e}"))? {
            Some(Up::Resize(size)) => break size,
            Some(Up::Detach) | None => return Ok(()),
            Some(_) => {}
        }
    };
    let pty = Arc::new(
        fleet_exec::pty(argv, size.rows, size.cols)
            .map_err(|e| format!("cannot start {argv:?}: {e}"))?,
    );
    let mut output = pty.reader().map_err(|e| e.to_string())?;
    let mut input = pty.writer().map_err(|e| e.to_string())?;
    let mut killer = pty.killer().map_err(|e| e.to_string())?;
    let bracketed = Arc::new(AtomicBool::new(false));
    send(&Down::Resized(size))?;
    {
        let pty = Arc::clone(&pty);
        let to_view = Arc::clone(&to_view);
        let bracketed = Arc::clone(&bracketed);
        std::thread::spawn(move || {
            loop {
                let wrote = match term_stream::read::<Up>(&mut from_view) {
                    Ok(Some(Up::Input(bytes))) => input.write_all(&bytes),
                    Ok(Some(Up::Paste(text))) if bracketed.load(Ordering::SeqCst) => {
                        input.write_all(term_stream::bracketed_paste(&text).as_bytes())
                    }
                    Ok(Some(Up::Paste(text))) => {
                        input.write_all(term_stream::paste_text(&text).as_bytes())
                    }
                    Ok(Some(Up::Resize(Size { rows, cols }))) => {
                        if pty.resize(rows, cols).is_ok()
                            && let Ok(mut w) = to_view.lock()
                        {
                            let _ =
                                term_stream::write(&mut *w, &Down::Resized(Size { rows, cols }));
                        }
                        Ok(())
                    }
                    Ok(Some(Up::Detach) | None) | Err(_) => break,
                };
                if wrote.and_then(|()| input.flush()).is_err() {
                    break;
                }
            }
            killer.kill();
        });
    }
    let mut modes = Modes::default();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match output.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                modes.read(&buf[..n], &bracketed);
                send(&Down::Output(buf[..n].to_vec()))?;
            }
        }
    }
    let exit = match pty.wait() {
        Ok(code) => Exit::Known {
            code: Some(i64::from(code)),
        },
        Err(e) => Exit::Unknown { why: e.to_string() },
    };
    let _ = send(&Down::Exit(exit));
    Ok(())
}

#[derive(Debug, Default)]
struct Modes {
    tail: Vec<u8>,
}

impl Modes {
    const ON: &[u8] = b"\x1b[?2004h";
    const OFF: &[u8] = b"\x1b[?2004l";

    fn read(&mut self, bytes: &[u8], bracketed: &AtomicBool) {
        let mut seen = std::mem::take(&mut self.tail);
        seen.extend_from_slice(bytes);
        let last = |needle: &[u8]| seen.windows(needle.len()).rposition(|w| w == needle);
        match (last(Self::ON), last(Self::OFF)) {
            (Some(on), Some(off)) => bracketed.store(on > off, Ordering::SeqCst),
            (Some(_), None) => bracketed.store(true, Ordering::SeqCst),
            (None, Some(_)) => bracketed.store(false, Ordering::SeqCst),
            (None, None) => {}
        }
        let keep = seen.len().saturating_sub(Self::ON.len() - 1);
        self.tail = seen.split_off(keep);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_digest_and_a_paste_keep_the_same_characters() {
        for c in '\0'..=char::MAX {
            let text = c.to_string();
            assert_eq!(
                fleet_api::signal::typed_text(&text),
                term_stream::paste_text(&text),
                "{c:?}"
            );
        }
    }
}
