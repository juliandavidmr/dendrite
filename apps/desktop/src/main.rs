#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod app_state;
mod bindings;
mod ui;

use std::{
    env,
    error::Error,
    ffi::OsString,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
};

use gpui::{
    AppContext, Application, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, point, px, size,
};
use gpui_component::Root;
use notes_storage::{NoteStore, SqliteNoteStore};

const DEFAULT_DB_FILE: &str = "dendrite.sqlite3";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Platform {
    MacOs,
    Windows,
    Unix,
}

#[derive(Debug, Eq, PartialEq)]
enum LaunchMode {
    Gui { db_path: PathBuf },
    Export { db_path: PathBuf, output: PathBuf },
}

fn non_empty(value: Option<OsString>) -> Option<OsString> {
    value.filter(|value| !value.is_empty())
}

fn resolve_default_database_path(
    platform: Platform,
    home: Option<OsString>,
    xdg_data_home: Option<OsString>,
    appdata: Option<OsString>,
    local_appdata: Option<OsString>,
    userprofile: Option<OsString>,
) -> PathBuf {
    let dir = match platform {
        Platform::MacOs => non_empty(home)
            .map(|home| PathBuf::from(home).join("Library/Application Support/Dendrite")),
        Platform::Windows => non_empty(appdata)
            .map(|base| PathBuf::from(base).join("Dendrite"))
            .or_else(|| non_empty(local_appdata).map(|base| PathBuf::from(base).join("Dendrite")))
            .or_else(|| {
                non_empty(userprofile)
                    .map(|base| PathBuf::from(base).join("AppData/Roaming/Dendrite"))
            }),
        Platform::Unix => non_empty(xdg_data_home)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .map(|base| base.join("dendrite"))
            .or_else(|| {
                non_empty(home).map(|home| PathBuf::from(home).join(".local/share/dendrite"))
            }),
    };
    match dir {
        Some(dir) => dir.join(DEFAULT_DB_FILE),
        None => PathBuf::from(DEFAULT_DB_FILE),
    }
}

fn default_database_path() -> PathBuf {
    let platform = if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Unix
    };
    resolve_default_database_path(
        platform,
        env::var_os("HOME"),
        env::var_os("XDG_DATA_HOME"),
        env::var_os("APPDATA"),
        env::var_os("LOCALAPPDATA"),
        env::var_os("USERPROFILE"),
    )
}

fn parse_launch_args<I>(args: I, default_db: PathBuf) -> Result<LaunchMode, &'static str>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter().peekable();
    if args
        .peek()
        .is_some_and(|arg| arg.to_str().is_some_and(|text| text.starts_with("-psn_")))
    {
        args.next();
    }
    let db_path = args.next().map(PathBuf::from).unwrap_or(default_db);
    let output = match args.next() {
        None => return Ok(LaunchMode::Gui { db_path }),
        Some(flag) if flag == "--export" => args.next().ok_or("Missing export path")?,
        Some(_) => return Err("Usage: notes-desktop [DATABASE [--export OUTPUT.md]]"),
    };
    if args.next().is_some() {
        return Err("Too many arguments");
    }
    Ok(LaunchMode::Export {
        db_path,
        output: PathBuf::from(output),
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let mode = parse_launch_args(env::args_os().skip(1), default_database_path())?;

    let db_path = match mode {
        LaunchMode::Export { db_path, output } => {
            if output.extension().is_none_or(|ext| ext != "md") {
                return Err("The export path must end in .md".into());
            }
            if !db_path.is_file() {
                return Err("Database file not found".into());
            }
            let store = SqliteNoteStore::open(db_path)?;
            let id = store.first_note_id()?.ok_or("No saved note to export")?;
            let markdown = store.get(id)?.ok_or("Note not found")?.markdown;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?
                .write_all(markdown.as_bytes())?;
            return Ok(());
        }
        LaunchMode::Gui { db_path } => db_path,
    };

    if let Some(parent) = db_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }

    let state = app_state::Desktop::new(SqliteNoteStore::open(&db_path)?)?;

    // Finder/Dock launches inherit a minimal PATH, so AI CLIs (claude, codex, …) would not
    // be found. Publish the common locations now and refine with the login-shell PATH.
    notes_ai::set_cli_search_path(notes_context::SystemExec::quick().search_path());
    std::thread::spawn(|| {
        notes_ai::set_cli_search_path(notes_context::SystemExec::discover().search_path());
    });

    // The saved preference (restored with the layout) may switch it again before first paint.
    notes_i18n::set_preference(notes_i18n::LanguagePreference::System);

    Application::new()
        .with_assets(ui::icons::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
            ui::init(cx);
            ui::theme::install(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    size(px(ui::theme::WINDOW_WIDTH), px(ui::theme::WINDOW_HEIGHT)),
                    cx,
                )),
                window_min_size: Some(size(px(820.0), px(560.0))),
                titlebar: Some(TitlebarOptions {
                    title: None,
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.0), px(16.0))),
                }),
                window_background: WindowBackgroundAppearance::Blurred,
                ..Default::default()
            };
            if let Err(error) = cx.open_window(options, |window, cx| {
                let editor = cx.new(|cx| ui::Editor::new(state, window, cx));
                cx.new(|cx| Root::new(editor, window, cx))
            }) {
                eprintln!("Unable to open the editor: {error}");
                cx.quit();
                return;
            }
            cx.activate(true);
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_database_path_per_platform() {
        assert_eq!(
            resolve_default_database_path(
                Platform::MacOs,
                Some("/Users/ada".into()),
                None,
                None,
                None,
                None,
            ),
            PathBuf::from("/Users/ada/Library/Application Support/Dendrite/dendrite.sqlite3")
        );
        assert_eq!(
            resolve_default_database_path(Platform::MacOs, Some("".into()), None, None, None, None,),
            PathBuf::from("dendrite.sqlite3")
        );

        assert_eq!(
            resolve_default_database_path(
                Platform::Windows,
                None,
                None,
                Some("C:\\Users\\ada\\AppData\\Roaming".into()),
                Some("C:\\Users\\ada\\AppData\\Local".into()),
                Some("C:\\Users\\ada".into()),
            ),
            PathBuf::from("C:\\Users\\ada\\AppData\\Roaming")
                .join("Dendrite")
                .join("dendrite.sqlite3")
        );
        assert_eq!(
            resolve_default_database_path(
                Platform::Windows,
                None,
                None,
                Some("".into()),
                Some("C:\\Users\\ada\\AppData\\Local".into()),
                Some("C:\\Users\\ada".into()),
            ),
            PathBuf::from("C:\\Users\\ada\\AppData\\Local")
                .join("Dendrite")
                .join("dendrite.sqlite3")
        );
        assert_eq!(
            resolve_default_database_path(
                Platform::Windows,
                None,
                None,
                None,
                None,
                Some("C:\\Users\\ada".into()),
            ),
            PathBuf::from("C:\\Users\\ada")
                .join("AppData/Roaming/Dendrite")
                .join("dendrite.sqlite3")
        );

        assert_eq!(
            resolve_default_database_path(
                Platform::Unix,
                Some("/home/ada".into()),
                Some("/var/lib/xdg".into()),
                None,
                None,
                None,
            ),
            PathBuf::from("/var/lib/xdg/dendrite/dendrite.sqlite3")
        );
        assert_eq!(
            resolve_default_database_path(
                Platform::Unix,
                Some("/home/ada".into()),
                Some("relative/xdg".into()),
                None,
                None,
                None,
            ),
            PathBuf::from("/home/ada/.local/share/dendrite/dendrite.sqlite3")
        );
        assert_eq!(
            resolve_default_database_path(
                Platform::Unix,
                Some("/home/ada".into()),
                None,
                None,
                None,
                None,
            ),
            PathBuf::from("/home/ada/.local/share/dendrite/dendrite.sqlite3")
        );
        assert_eq!(
            resolve_default_database_path(Platform::Unix, None, None, None, None, None),
            PathBuf::from("dendrite.sqlite3")
        );
    }

    #[test]
    fn parses_launch_args_and_skips_macos_psn_flag() {
        let default = PathBuf::from("/default/dendrite.sqlite3");

        assert_eq!(
            parse_launch_args([], default.clone()),
            Ok(LaunchMode::Gui {
                db_path: default.clone()
            })
        );
        assert_eq!(
            parse_launch_args(["-psn_0_123456".into()], default.clone()),
            Ok(LaunchMode::Gui {
                db_path: default.clone()
            })
        );
        assert_eq!(
            parse_launch_args(
                ["-psn_0_123456".into(), "custom.sqlite3".into()],
                default.clone()
            ),
            Ok(LaunchMode::Gui {
                db_path: PathBuf::from("custom.sqlite3")
            })
        );
        assert_eq!(
            parse_launch_args(["custom.sqlite3".into()], default.clone()),
            Ok(LaunchMode::Gui {
                db_path: PathBuf::from("custom.sqlite3")
            })
        );
        assert_eq!(
            parse_launch_args(
                ["custom.sqlite3".into(), "--export".into(), "out.md".into()],
                default.clone()
            ),
            Ok(LaunchMode::Export {
                db_path: PathBuf::from("custom.sqlite3"),
                output: PathBuf::from("out.md")
            })
        );

        assert_eq!(
            parse_launch_args(["--unknown".into()], default.clone()),
            Ok(LaunchMode::Gui {
                db_path: PathBuf::from("--unknown")
            })
        );
        assert_eq!(
            parse_launch_args(
                ["custom.sqlite3".into(), "--unknown".into()],
                default.clone()
            ),
            Err("Usage: notes-desktop [DATABASE [--export OUTPUT.md]]")
        );
        assert_eq!(
            parse_launch_args(
                ["custom.sqlite3".into(), "--export".into()],
                default.clone()
            ),
            Err("Missing export path")
        );
        assert_eq!(
            parse_launch_args(
                [
                    "custom.sqlite3".into(),
                    "--export".into(),
                    "out.md".into(),
                    "extra".into()
                ],
                default
            ),
            Err("Too many arguments")
        );
    }
}
