//! Tool registry: is a tool installed, recent enough, and authenticated?

use std::{fmt, path::PathBuf, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{exec::Exec, manifest::ProviderManifest};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolId {
    Gh,
    Curl,
    Node,
    Bun,
    Bash,
}

impl ToolId {
    pub const ALL: [Self; 5] = [Self::Gh, Self::Curl, Self::Node, Self::Bun, Self::Bash];

    pub fn bin(self) -> &'static str {
        match self {
            Self::Gh => "gh",
            Self::Curl => "curl",
            Self::Node => "node",
            Self::Bun => "bun",
            Self::Bash => "bash",
        }
    }

    /// Display name in cards and notifications.
    pub fn label(self) -> &'static str {
        match self {
            Self::Gh => "GitHub CLI (gh)",
            Self::Curl => "curl",
            Self::Node => "Node.js",
            Self::Bun => "Bun",
            Self::Bash => "Bash",
        }
    }

    /// Monogram for the compact top-bar badge.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Gh => "gh",
            Self::Curl => "curl",
            Self::Node => "node",
            Self::Bun => "bun",
            Self::Bash => "sh",
        }
    }

    fn version_args(self) -> &'static [&'static str] {
        &["--version"]
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.bin() == text)
    }
}

impl fmt::Display for ToolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.bin())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// First `N.N[.N]` in `text`, e.g. `gh version 2.62.0 (2024-11-14)` → 2.62.0 and
    /// `v20.11.1` → 20.11.1.
    pub fn find_in(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i].is_ascii_digit()
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'v')
            {
                let rest = &text[i..];
                let end = rest
                    .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                    .unwrap_or(rest.len());
                let parts: Vec<u32> = rest[..end]
                    .split('.')
                    .filter(|p| !p.is_empty())
                    .map_while(|p| p.parse().ok())
                    .collect();
                if parts.len() >= 2 {
                    return Some(Self(parts[0], parts[1], parts.get(2).copied().unwrap_or(0)));
                }
                i += end.max(1);
            } else {
                i += 1;
            }
        }
        None
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ToolStatus {
    Missing,
    Outdated { found: String, min: String },
    NeedsAuth { version: String },
    Ready { version: String },
}

impl ToolStatus {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    pub fn version(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::Outdated { found, .. } => Some(found),
            Self::NeedsAuth { version } | Self::Ready { version } => Some(version),
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Missing => "not installed".into(),
            Self::Outdated { found, min } => format!("v{found} · needs ≥ {min}"),
            Self::NeedsAuth { version } => format!("v{version} · not signed in"),
            Self::Ready { version } => format!("v{version}"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolInfo {
    pub id: ToolId,
    pub status: ToolStatus,
    pub path: Option<PathBuf>,
}

/// Detects every known tool. Requirements (minimum version, auth check) come from the
/// manifests that use the tool; tools no manifest needs are still reported.
pub fn detect_tools(exec: &dyn Exec, manifests: &[ProviderManifest]) -> Vec<ToolInfo> {
    ToolId::ALL
        .into_iter()
        .map(|id| detect_tool(exec, id, manifests))
        .collect()
}

pub fn detect_tool(exec: &dyn Exec, id: ToolId, manifests: &[ProviderManifest]) -> ToolInfo {
    let requires = manifests
        .iter()
        .filter(|m| m.tool == id && m.enabled)
        .map(|m| &m.requires);
    let min_version = requires
        .clone()
        .filter_map(|r| r.min_version.as_deref().and_then(Version::find_in))
        .max();
    let auth_check = requires.filter_map(|r| r.auth_check.clone()).next();

    let Some(path) = exec.which(id.bin()) else {
        return ToolInfo {
            id,
            status: ToolStatus::Missing,
            path: None,
        };
    };
    let args: Vec<String> = id.version_args().iter().map(|s| s.to_string()).collect();
    let version = exec
        .run(&path, &args, Duration::from_secs(5))
        .ok()
        .and_then(|out| Version::find_in(&out.stdout).or_else(|| Version::find_in(&out.stderr)));
    let shown = version.map_or_else(|| "?".to_owned(), |v| v.to_string());
    let status = if let (Some(found), Some(min)) = (version, min_version)
        && found < min
    {
        ToolStatus::Outdated {
            found: found.to_string(),
            min: min.to_string(),
        }
    } else if let Some(check) = auth_check
        && !exec
            .run(&path, &check, Duration::from_secs(8))
            .is_ok_and(|out| out.success())
    {
        ToolStatus::NeedsAuth { version: shown }
    } else {
        ToolStatus::Ready { version: shown }
    };
    ToolInfo {
        id,
        status,
        path: Some(path),
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::{
        collections::HashMap,
        io,
        path::{Path, PathBuf},
        sync::Mutex,
        time::Duration,
    };

    use crate::exec::{CmdOutput, Exec};

    /// Scripted executor: `bin args…` → output. Records every call.
    #[derive(Default)]
    pub struct FakeExec {
        pub installed: Vec<&'static str>,
        pub responses: HashMap<String, CmdOutput>,
        pub calls: Mutex<Vec<String>>,
    }

    impl FakeExec {
        pub fn ok(stdout: &str) -> CmdOutput {
            CmdOutput {
                stdout: stdout.into(),
                exit_code: Some(0),
                ..CmdOutput::default()
            }
        }

        pub fn fail(stderr: &str) -> CmdOutput {
            CmdOutput {
                stderr: stderr.into(),
                exit_code: Some(1),
                ..CmdOutput::default()
            }
        }
    }

    impl Exec for FakeExec {
        fn which(&self, bin: &str) -> Option<PathBuf> {
            self.installed
                .contains(&bin)
                .then(|| PathBuf::from(format!("/fake/{bin}")))
        }

        fn run(&self, program: &Path, args: &[String], _: Duration) -> io::Result<CmdOutput> {
            let bin = program.file_name().unwrap().to_string_lossy();
            let line = format!("{bin} {}", args.join(" "));
            self.calls.lock().unwrap().push(line.clone());
            let key = self
                .responses
                .keys()
                .filter(|k| line.starts_with(k.as_str()))
                .max_by_key(|k| k.len())
                .cloned();
            Ok(key
                .and_then(|k| self.responses.get(&k).cloned())
                .unwrap_or_else(|| Self::fail("unscripted")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fake::FakeExec, *};
    use crate::manifest::builtin_providers;

    #[test]
    fn parses_versions_from_tool_banners() {
        assert_eq!(
            Version::find_in("gh version 2.62.0 (2024-11-14)\nhttps://github.com/cli/cli"),
            Some(Version(2, 62, 0))
        );
        assert_eq!(Version::find_in("v20.11.1"), Some(Version(20, 11, 1)));
        assert_eq!(
            Version::find_in("curl 8.7.1 (x86_64-apple-darwin23.0)"),
            Some(Version(8, 7, 1))
        );
        assert_eq!(Version::find_in("1.1"), Some(Version(1, 1, 0)));
        assert_eq!(Version::find_in("no version"), None);
    }

    #[test]
    fn classifies_missing_outdated_unauthenticated_and_ready() {
        let manifests = builtin_providers();
        let mut exec = FakeExec {
            installed: vec!["gh", "curl"],
            ..FakeExec::default()
        };
        exec.responses
            .insert("gh --version".into(), FakeExec::ok("gh version 2.10.0"));
        exec.responses
            .insert("curl --version".into(), FakeExec::ok("curl 8.7.1"));
        let tools = detect_tools(&exec, &manifests);
        let status = |id| tools.iter().find(|t| t.id == id).unwrap().status.clone();
        assert_eq!(
            status(ToolId::Gh),
            ToolStatus::Outdated {
                found: "2.10.0".into(),
                min: "2.20.0".into()
            }
        );
        assert_eq!(status(ToolId::Bun), ToolStatus::Missing);
        assert!(status(ToolId::Curl).is_ready());

        exec.responses
            .insert("gh --version".into(), FakeExec::ok("gh version 2.62.0"));
        exec.responses
            .insert("gh auth status".into(), FakeExec::fail("not logged in"));
        assert_eq!(
            detect_tool(&exec, ToolId::Gh, &manifests).status,
            ToolStatus::NeedsAuth {
                version: "2.62.0".into()
            }
        );
        exec.responses
            .insert("gh auth status".into(), FakeExec::ok("Logged in"));
        assert!(detect_tool(&exec, ToolId::Gh, &manifests).status.is_ready());
    }
}
