//! System clipboard access through `pbcopy`, behind a trait so tests can record copies.

use std::{
    io::{self, Write},
    process::{Command, Stdio},
};

pub(crate) trait Clipboard {
    fn copy(&mut self, text: &str) -> io::Result<()>;
}

pub(crate) struct Pbcopy;

impl Clipboard for Pbcopy {
    fn copy(&mut self, text: &str) -> io::Result<()> {
        let mut child = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(text.as_bytes())?;
        let status = child.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("pbcopy exited with {status}")))
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    /// Records every copy so a test can inspect it after handing the box to the app.
    #[derive(Clone, Default)]
    pub(crate) struct Recorder(pub(crate) Rc<RefCell<Vec<String>>>);

    impl Clipboard for Recorder {
        fn copy(&mut self, text: &str) -> io::Result<()> {
            self.0.borrow_mut().push(text.to_owned());
            Ok(())
        }
    }
}
