use std::{
    env,
    error::Error,
    fs::OpenOptions,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{
    App, AppContext, Application, Context, Entity, SharedString, Subscription, TitlebarOptions,
    Window, WindowOptions, div, prelude::*,
};
use gpui_component::{
    ActiveTheme, Root,
    button::Button,
    input::{Input, InputEvent, InputState},
};
use notes_domain::{InlineAnnotation, Note, NoteId, SyncMeta};
use notes_eval::annotate;
use notes_storage::{NoteStore, SqliteNoteStore};

struct Editor {
    note: Note,
    input: Entity<InputState>,
    store: SqliteNoteStore,
    annotations: Vec<InlineAnnotation>,
    status: SharedString,
    _subscription: Subscription,
}

impl Editor {
    fn new(
        note: Note,
        store: SqliteNoteStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).multi_line(true).rows(12));
        input.update(cx, |input, cx| {
            input.set_value(note.markdown.clone(), window, cx);
            input.focus(window, cx);
        });
        let annotations = annotate(&note.markdown);
        let subscription = cx.subscribe(&input, |editor, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                editor.annotations = annotate(&input.read(cx).value());
                editor.status = "Unsaved changes".into();
                cx.notify();
            }
        });
        Self {
            note,
            input,
            store,
            annotations,
            status: "Ready".into(),
            _subscription: subscription,
        }
    }

    fn save(&mut self, cx: &App) -> Result<(), Box<dyn Error>> {
        let updated = Note {
            id: self.note.id,
            title: self.note.title.clone(),
            markdown: self.input.read(cx).value().to_string(),
            sync: SyncMeta {
                revision: self
                    .note
                    .sync
                    .revision
                    .checked_add(1)
                    .ok_or("Revision overflow")?,
                modified_at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)?
                    .as_millis()
                    .try_into()?,
                ..self.note.sync
            },
        };
        self.store.save(&updated)?;
        self.note = updated;
        Ok(())
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.input.read(cx).value();
        let save = Button::new("save-note")
            .label("Save note")
            .on_click(cx.listener(|editor, _, _, cx| {
                editor.status = match editor.save(cx) {
                    Ok(()) => "Saved locally".into(),
                    Err(error) => format!("Save failed: {error}").into(),
                };
                cx.notify();
            }));

        // shortcut: use a separate annotation pane until editor layout exposes a stable decoration seam.
        div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(save)
                    .child(self.status.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
                    .child(
                        div()
                            .id("annotations")
                            .w_56()
                            .max_h_72()
                            .overflow_y_scroll()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Inline annotations")
                            .children(self.annotations.iter().filter_map(|annotation| {
                                let expression = text.get(annotation.source_bytes.clone())?;
                                Some(div().child(format!("{expression} = {}", annotation.display)))
                            })),
                    ),
            )
    }
}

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

    let store = SqliteNoteStore::open(path)?;
    let note = match store.first_note_id()? {
        Some(id) => store.get(id)?.ok_or("Note not found")?,
        None => Note {
            id: NoteId(uuid::Uuid::new_v4()),
            title: String::new(),
            markdown: "2 + 3 * 4 =".into(),
            sync: SyncMeta {
                revision: 0,
                modified_at_ms: 0,
                created_at_ms: 0,
                deleted: false,
            },
        },
    };

    Application::new().run(move |cx| {
        gpui_component::init(cx);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Reactive Notes".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        if let Err(error) = cx.open_window(options, |window, cx| {
            let editor = cx.new(|cx| Editor::new(note, store, window, cx));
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
