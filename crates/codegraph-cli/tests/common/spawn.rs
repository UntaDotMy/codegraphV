//! Starting a binary that was just copied, for the CLI integration tests that do.

use std::{
    io,
    process::{Child, Command},
    thread,
    time::Duration,
};

/// Spawns a command, retrying while its program is busy: until another test thread's fork has let go of the copy's write descriptor, the kernel refuses to start a binary that was just copied (ETXTBSY).
/// Every other error is returned at once. @param command: what to spawn.
pub fn spawn_retrying(command: &mut Command) -> io::Result<Child> {
    const ATTEMPTS: u32 = 50;
    const PAUSE: Duration = Duration::from_millis(10);
    let mut attempt = 1;
    loop {
        match command.spawn() {
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy && attempt < ATTEMPTS => {
                attempt += 1;
                thread::sleep(PAUSE);
            }
            result => return result,
        }
    }
}
