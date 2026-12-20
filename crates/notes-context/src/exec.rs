//! Running local tools: argv only (never a shell string), bounded time and output, and a
//! PATH resolved from the user's login shell because macOS GUI apps don't inherit it.

use std::{
    collections::HashSet,
    env, io,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CmdOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
}

impl CmdOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out
    }
}

/// Process boundary, injectable so detection and providers are testable without tools.
pub trait Exec: Send + Sync {
    /// Absolute path of `bin` on the resolved search path.
    fn which(&self, bin: &str) -> Option<PathBuf>;
    fn run(&self, program: &Path, args: &[String], timeout: Duration) -> io::Result<CmdOutput>;
}

#[derive(Clone, Debug)]
pub struct SystemExec {
    search_path: String,
}

impl SystemExec {
    /// Resolves the login-shell PATH plus common tool locations (Homebrew, bun, volta, mise,
    /// asdf, nvm). Blocks for up to ~3 s: call it off the UI thread.
    pub fn discover() -> Self {
        let home = env::var_os("HOME").map(PathBuf::from);
        let login = login_shell_path();
        let inherited = env::var("PATH").unwrap_or_default();
        Self::with_path(build_search_path(&[&login, &inherited], home.as_deref()))
    }

    /// Inherited PATH plus the common tool locations, without spawning the login shell.
    /// Instant, so it is safe on the UI thread; [`Self::discover`] is more complete.
    pub fn quick() -> Self {
        let home = env::var_os("HOME").map(PathBuf::from);
        let inherited = env::var("PATH").unwrap_or_default();
        Self::with_path(build_search_path(&[&inherited], home.as_deref()))
    }

    pub fn with_path(search_path: String) -> Self {
        Self { search_path }
    }

    pub fn search_path(&self) -> &str {
        &self.search_path
    }
}

fn login_shell_path() -> String {
    let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let exec = SystemExec::with_path(env::var("PATH").unwrap_or_default());
    exec.run(
        Path::new(&shell),
        &["-lc".into(), "printf %s \"$PATH\"".into()],
        Duration::from_secs(3),
    )
    .ok()
    .filter(CmdOutput::success)
    .map(|out| out.stdout.trim().to_owned())
    .unwrap_or_default()
}

pub fn build_search_path(sources: &[&str], home: Option<&Path>) -> String {
    let mut dirs: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |dir: String| {
        if !dir.is_empty() && seen.insert(dir.clone()) {
            dirs.push(dir);
        }
    };
    for source in sources {
        for dir in source.split(':') {
            push(dir.to_owned());
        }
    }
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        push(dir.into());
    }
    if let Some(home) = home {
        for rel in [
            ".bun/bin",
            ".volta/bin",
            ".local/share/mise/shims",
            ".asdf/shims",
            ".local/bin",
            ".cargo/bin",
        ] {
            push(home.join(rel).to_string_lossy().into_owned());
        }
        // nvm installs one bin dir per Node version: take the newest.
        if let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) {
            let latest = entries
                .flatten()
                .map(|e| e.path())
                .filter_map(|path| {
                    let name = path.file_name()?.to_string_lossy().into_owned();
                    Some((crate::tools::Version::find_in(&name)?, path))
                })
                .max_by_key(|(version, _)| *version)
                .map(|(_, path)| path);
            if let Some(latest) = latest {
                push(latest.join("bin").to_string_lossy().into_owned());
            }
        }
    }
    dirs.join(":")
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

impl Exec for SystemExec {
    fn which(&self, bin: &str) -> Option<PathBuf> {
        if bin.contains('/') {
            return is_executable(Path::new(bin)).then(|| PathBuf::from(bin));
        }
        self.search_path
            .split(':')
            .filter(|dir| !dir.is_empty())
            .map(|dir| Path::new(dir).join(bin))
            .find(|candidate| is_executable(candidate))
    }

    fn run(&self, program: &Path, args: &[String], timeout: Duration) -> io::Result<CmdOutput> {
        let mut child = Command::new(program)
            .args(args)
            .env("PATH", &self.search_path)
            // Tools must never block on a prompt the user cannot see.
            .env("GH_PROMPT_DISABLED", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().map(reader);
        let stderr = child.stderr.take().map(reader);
        let start = Instant::now();
        let (exit_code, timed_out) = loop {
            if let Some(status) = child.try_wait()? {
                break (status.code(), false);
            }
            if start.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                break (None, true);
            }
            thread::sleep(Duration::from_millis(8));
        };
        let collect = |handle: Option<thread::JoinHandle<Vec<u8>>>| {
            handle
                .and_then(|h| h.join().ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default()
        };
        Ok(CmdOutput {
            stdout: collect(stdout),
            stderr: collect(stderr),
            exit_code,
            timed_out,
        })
    }
}

fn reader(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = MAX_OUTPUT_BYTES.saturating_sub(out.len());
                    out.extend_from_slice(&buf[..n.min(room)]);
                }
            }
        }
        out
    })
}

/// Human-readable command line for transparency UIs. Long arguments (GraphQL queries) are
/// elided; nothing here is ever executed.
pub fn display_command(program: &str, args: &[String]) -> String {
    let mut parts = vec![program.to_owned()];
    for arg in args {
        let shown = if arg.len() > 48 {
            match arg.split_once('=') {
                Some((name, _)) => format!("{name}=…"),
                None => "…".into(),
            }
        } else if arg.contains(' ') {
            format!("'{arg}'")
        } else {
            arg.clone()
        };
        parts.push(shown);
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_path_dedupes_and_adds_known_locations() {
        let path = build_search_path(&["/a:/b", "/b:/c"], Some(Path::new("/home/u")));
        let dirs: Vec<&str> = path.split(':').collect();
        assert_eq!(&dirs[..3], ["/a", "/b", "/c"]);
        assert!(dirs.contains(&"/opt/homebrew/bin"));
        assert!(dirs.contains(&"/home/u/.bun/bin"));
        assert_eq!(dirs.iter().filter(|d| **d == "/b").count(), 1);
    }

    #[test]
    fn display_command_elides_long_arguments() {
        let query = format!("query={}", "x".repeat(200));
        assert_eq!(
            display_command("gh", &["api".into(), "graphql".into(), "-f".into(), query]),
            "gh api graphql -f query=…"
        );
    }

    #[cfg(unix)]
    #[test]
    fn runs_with_timeout_and_captures_output() {
        let exec = SystemExec::with_path("/usr/bin:/bin".into());
        let sh = exec.which("sh").expect("sh exists");
        let out = exec
            .run(
                &sh,
                &["-c".into(), "echo hi; echo err >&2".into()],
                Duration::from_secs(5),
            )
            .unwrap();
        assert!(out.success());
        assert_eq!(out.stdout.trim(), "hi");
        assert_eq!(out.stderr.trim(), "err");
        let slow = exec
            .run(
                &sh,
                &["-c".into(), "sleep 5".into()],
                Duration::from_millis(100),
            )
            .unwrap();
        assert!(slow.timed_out);
    }
}
