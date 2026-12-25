//! Files the kit opens. A name can lead to a pipe or a device, where an open or
//! a read waits for someone else; the host lets an edit through once its hook
//! has waited too long. So every open returns at once, and only a regular file
//! is used.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// `file` opened with `options`, when it is a regular file.
pub fn open(file: &Path, options: &mut OpenOptions) -> Option<File> {
    let f = options.custom_flags(libc::O_NONBLOCK).open(file).ok()?;
    f.metadata().ok()?.is_file().then_some(f)
}

/// The text of `file`, or `None` when it is not a regular file of UTF-8.
pub fn read(file: &Path) -> Option<String> {
    let mut text = String::new();
    open(file, OpenOptions::new().read(true))?
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}
