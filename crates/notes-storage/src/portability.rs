use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use notes_domain::Note;
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};

use crate::StoreError;

pub(crate) fn write_markdown(
    path: &Path,
    markdown: &str,
    overwrite: bool,
) -> Result<(), StoreError> {
    publish(path, overwrite, |_, mut file| {
        file.write_all(markdown.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })
}

/// Puts `title` on the first line of `markdown` unless its first non-empty line already reads
/// as that title (ignoring heading and inline marks). The line is escaped so it stays plain text.
pub(crate) fn with_title_line(title: &str, markdown: String) -> String {
    if title.is_empty() {
        return markdown;
    }
    let plain = |line: &str| {
        notes_domain::runs_plain_text(&notes_domain::parse_inline_markdown(
            line.trim().trim_start_matches('#').trim(),
        ))
    };
    let first = markdown
        .lines()
        .map(plain)
        .find(|line| !line.trim().is_empty());
    if first.is_some_and(|first| first.trim() == title) {
        return markdown;
    }
    let newline = if markdown.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let line = notes_domain::escape_line_start(notes_domain::escape_markdown_text(title));
    if markdown.is_empty() {
        line
    } else {
        format!("{line}{newline}{markdown}")
    }
}

pub(crate) fn export_all(dir: &Path, notes: Vec<Note>) -> Result<Vec<PathBuf>, StoreError> {
    fs::create_dir_all(dir)?;
    let mut paths = Vec::with_capacity(notes.len());
    for note in notes {
        let stem: String = note
            .title
            .chars()
            .take(56)
            .map(|ch| {
                if ch.is_alphanumeric() || matches!(ch, '-' | '_') {
                    ch
                } else {
                    '-'
                }
            })
            .collect();
        let stem = stem.trim_matches('-');
        let stem = if stem.is_empty() { "note" } else { stem };
        // Windows interprets device names even with an extension.
        let device = stem.to_ascii_uppercase();
        let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || ["COM", "LPT"].iter().any(|prefix| {
                device.strip_prefix(prefix).is_some_and(|n| {
                    matches!(
                        n,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
        let stem = if reserved {
            format!("note-{stem}")
        } else {
            stem.to_owned()
        };
        for suffix in 1.. {
            let path = if suffix == 1 {
                dir.join(format!("{stem}.md"))
            } else {
                dir.join(format!("{stem}-{suffix}.md"))
            };
            match write_markdown(&path, &note.markdown, false) {
                Ok(()) => {
                    paths.push(path);
                    break;
                }
                Err(StoreError::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(paths)
}

pub(crate) fn backup(source: &Connection, path: &Path) -> Result<(), StoreError> {
    publish(path, false, |temp, file| {
        let mut destination = Connection::open_with_flags(temp, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        match Backup::new(source, &mut destination)?.step(-1)? {
            StepResult::Done => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "SQLite backup did not complete",
                )
                .into());
            }
        }
        destination.close().map_err(|(_, error)| error)?;
        file.sync_all()?;
        Ok(())
    })
}

fn publish(
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&Path, File) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);

    if !overwrite && path.symlink_metadata().is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
    }
    let dir = path.parent().unwrap_or_else(|| Path::new(""));
    let (temp, file) = loop {
        let temp = dir.join(format!(
            ".notes-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        if temp.file_name() == path.file_name() {
            continue;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    };
    let result = write(&temp, file).and_then(|()| {
        if overwrite {
            fs::rename(&temp, path)?;
        } else {
            fs::hard_link(&temp, path)?;
        }
        Ok(())
    });
    let _ = fs::remove_file(temp);
    result
}
