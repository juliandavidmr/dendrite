mod app_state;
mod ui;

use std::{env, error::Error, fs::OpenOptions, io::Write, path::Path};

use gpui::{AppContext, Application, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_component::Root;
use notes_storage::{NoteStore, SqliteNoteStore};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().unwrap_or_else(|| "notes.sqlite3".into());
    let export = match args.next() {
        None => None,
        Some(flag) if flag == "--export" => Some(args.next().ok_or("Missing export path")?),
        Some(_) => return Err("Usage: notes-desktop [DATABASE [--export OUTPUT.md]]".into()),
    };
    if args.next().is_some() {
        return Err("Too many arguments".into());
    }

    if let Some(output) = export {
        if Path::new(&output).extension().is_none_or(|ext| ext != "md") {
            return Err("The export path must end in .md".into());
        }
        if !Path::new(&path).is_file() {
            return Err("Database file not found".into());
        }
        let store = SqliteNoteStore::open(path)?;
        let id = store.first_note_id()?.ok_or("No saved note to export")?;
        let markdown = store.markdown(id)?.ok_or("Note not found")?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)?
            .write_all(markdown.as_bytes())?;
        return Ok(());
    }

    let state = app_state::Desktop::new(SqliteNoteStore::open(path)?)?;

    Application::new()
        .with_assets(ui::icons::Assets)
        .run(move |cx| {
        gpui_component::init(cx);
        ui::theme::install(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(
                size(px(ui::theme::WINDOW_WIDTH), px(ui::theme::WINDOW_HEIGHT)),
                cx,
            )),
            titlebar: Some(TitlebarOptions {
                title: Some("Dendrite".into()),
                ..Default::default()
            }),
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
