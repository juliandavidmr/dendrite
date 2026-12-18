use std::{
    io::{self, Read},
    os::{
        fd::OwnedFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{Capture, ExecutionOutput, RunnerPolicy};

pub(super) fn run(code: &str, policy: &RunnerPolicy) -> io::Result<ExecutionOutput> {
    let start = Instant::now();
    let timeout = Duration::from_millis(policy.timeout_ms);
    if timeout.is_zero() {
        return Ok(ExecutionOutput {
            timed_out: true,
            ..ExecutionOutput::default()
        });
    }

    let (mut stdout, child_stdout) = pipe()?;
    let (mut stderr, child_stderr) = pipe()?;
    let mut child = Shell(Some(
        Command::new("/bin/bash")
            .args(["-c", code])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(child_stdout)
            .stderr(child_stderr)
            .process_group(0)
            .spawn()?,
    ));

    let mut out = Capture::default();
    let mut err = Capture::default();
    let mut remaining = policy.max_output_bytes;
    let mut out_eof = false;
    let mut err_eof = false;
    let (exit_code, timed_out) = loop {
        if start.elapsed() >= timeout {
            drop(child);
            break (None, true);
        }
        // Alternate streams and bound each read so a writer cannot starve the deadline.
        let out_read = drain(&mut stdout, &mut out, &mut remaining, &mut out_eof)?;
        let err_read = drain(&mut stderr, &mut err, &mut remaining, &mut err_eof)?;
        if out_eof
            && err_eof
            && let Some(status) = child.0.as_mut().expect("running shell").try_wait()?
        {
            child.0 = None;
            break (status.code(), false);
        }
        if !out_read && !err_read {
            thread::sleep(
                timeout
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_millis(2)),
            );
        }
    };

    Ok(ExecutionOutput {
        exit_code,
        timed_out,
        duration_ms: start.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
        truncated: out.truncated || err.truncated,
        stdout: out.into_text(),
        stderr: err.into_text(),
        value: None,
    })
}

fn pipe() -> io::Result<(UnixStream, Stdio)> {
    let (reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    Ok((reader, Stdio::from(OwnedFd::from(writer))))
}

fn drain(
    stream: &mut UnixStream,
    capture: &mut Capture,
    budget: &mut usize,
    eof: &mut bool,
) -> io::Result<bool> {
    if *eof {
        return Ok(false);
    }
    let mut buffer = [0; 8192];
    match stream.read(&mut buffer) {
        Ok(0) => {
            *eof = true;
            Ok(false)
        }
        Ok(len) => {
            capture.push(&buffer[..len], budget);
            Ok(true)
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

struct Shell(Option<Child>);

impl Drop for Shell {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            // SAFETY: the unreaped child owns a fresh process group at its PID.
            unsafe {
                kill(-(child.id() as i32), 9);
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
