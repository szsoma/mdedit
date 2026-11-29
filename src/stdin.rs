//! Read standard input on a background thread so `--view -` shows text as it arrives.

use std::{
    io::{self, Read},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

pub(crate) struct StdinStream {
    rx: Receiver<Vec<u8>>,
    pending: Vec<u8>,
    done: bool,
}

impl StdinStream {
    pub(crate) fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut stdin = io::stdin().lock();
            let mut buf = [0u8; 8192];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Self::from_receiver(rx)
    }

    pub(crate) fn from_receiver(rx: Receiver<Vec<u8>>) -> Self {
        Self {
            rx,
            pending: Vec::new(),
            done: false,
        }
    }

    pub(crate) fn is_done(&self) -> bool {
        self.done
    }

    /// Text decoded since the last call.
    pub(crate) fn drain(&mut self) -> String {
        loop {
            match self.rx.try_recv() {
                Ok(chunk) => self.pending.extend_from_slice(&chunk),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.done = true;
                    break;
                }
            }
        }
        decode_available(&mut self.pending, self.done)
    }
}

/// Decode as much of `pending` as possible. Invalid bytes become U+FFFD; an incomplete
/// trailing character stays in `pending` unless `eof`.
pub(crate) fn decode_available(pending: &mut Vec<u8>, eof: bool) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(text) => {
                out.push_str(text);
                pending.clear();
                return out;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.push_str(std::str::from_utf8(&pending[..valid]).expect("valid prefix"));
                match e.error_len() {
                    Some(bad) => {
                        out.push('\u{FFFD}');
                        pending.drain(..valid + bad);
                    }
                    None if eof => {
                        out.push('\u{FFFD}');
                        pending.clear();
                        return out;
                    }
                    None => {
                        pending.drain(..valid);
                        return out;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_split_and_invalid_utf8() {
        let e = "é".as_bytes();
        let mut p = e[..1].to_vec();
        assert_eq!(
            decode_available(&mut p, false),
            "",
            "waits for the rest of the character"
        );
        p.extend_from_slice(&e[1..]);
        p.extend_from_slice(b"a\xffb");
        assert_eq!(decode_available(&mut p, false), "éa\u{FFFD}b");
        p.extend_from_slice(&e[..1]);
        assert_eq!(
            decode_available(&mut p, true),
            "\u{FFFD}",
            "a cut-off character at EOF"
        );
        assert!(p.is_empty());
    }

    #[test]
    fn drains_until_sender_closes() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = StdinStream::from_receiver(rx);
        tx.send(b"a".to_vec()).unwrap();
        tx.send(b"b".to_vec()).unwrap();
        assert_eq!(s.drain(), "ab");
        assert!(!s.is_done());
        drop(tx);
        assert_eq!(s.drain(), "");
        assert!(s.is_done());
    }
}
