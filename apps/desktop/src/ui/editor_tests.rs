//! Keyboard-level regression tests: drive the real `Editor` through gpui's test platform and
//! simulated keystrokes, the way a user coming from Notion/Obsidian would type.

use gpui::{
    AppContext as _, Entity, EntityInputHandler as _, Focusable as _, TestAppContext,
    VisualTestContext,
};
use notes_domain::{BlockKind, NoteId};
use notes_storage::SqliteNoteStore;

use super::{Editor, palette::PaletteMode, theme};
use crate::app_state::Desktop;

fn setup<'a>(
    cx: &'a mut TestAppContext,
    notes: &[&str],
) -> (Entity<Editor>, &'a mut VisualTestContext, Vec<NoteId>) {
    cx.update(|cx| {
        gpui_component::init(cx);
        super::actions::bind(cx);
        theme::install(cx);
    });
    let mut state = Desktop::new(SqliteNoteStore::open(":memory:").unwrap()).unwrap();
    let mut ids = Vec::new();
    for markdown in notes {
        let title = markdown
            .lines()
            .next()
            .unwrap_or("")
            .trim_start_matches("# ");
        let id = state.create_titled(title).unwrap();
        state.edit((*markdown).to_owned()).unwrap();
        ids.push(id);
    }
    if let Some(first) = ids.first() {
        state.open(*first).unwrap();
    }
    let mut slot = None;
    let window = cx.add_window(|window, cx| {
        let editor = cx.new(|cx| Editor::new(state, window, cx));
        slot = Some(editor.clone());
        gpui_component::Root::new(editor, window, cx)
    });
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.run_until_parked();
    (slot.unwrap(), cx, ids)
}

fn focus_block(editor: &Entity<Editor>, cx: &mut VisualTestContext, index: usize, offset: usize) {
    editor.update_in(cx, |editor, window, cx| {
        let id = editor.blocks.doc.blocks[index].id;
        editor.focus_block(id, Some(offset), window, cx);
    });
    cx.run_until_parked();
}

fn texts(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |editor, _| {
        editor
            .blocks
            .doc
            .blocks
            .iter()
            .map(|block| block.plain_text())
            .collect()
    })
}

#[gpui::test]
fn cmd_shift_arrows_move_the_focused_block(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none\ntwo\nthree"]);
    focus_block(&editor, cx, 1, 0);
    cx.simulate_keystrokes("cmd-shift-down");
    assert_eq!(texts(&editor, cx), ["Doc", "two", "one", "three"]);
    cx.simulate_keystrokes("cmd-shift-up cmd-shift-up");
    assert_eq!(texts(&editor, cx), ["one", "Doc", "two", "three"]);
    // Undo restores the order in one step per move.
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(texts(&editor, cx), ["Doc", "one", "two", "three"]);
}

#[gpui::test]
fn escape_selects_the_block_and_typing_no_longer_edits_it(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none\ntwo\nthree\nfour"]);
    focus_block(&editor, cx, 4, 0);
    cx.simulate_keystrokes("escape shift-up shift-up shift-up");
    let selected = editor.read_with(cx, |editor, _| editor.blocks.ordered_selection().len());
    assert_eq!(selected, 4, "Shift+Up keeps growing the selection upwards");
    cx.simulate_input("x");
    assert_eq!(texts(&editor, cx), ["Doc", "one", "two", "three", "four"]);
    cx.simulate_keystrokes("backspace");
    assert_eq!(texts(&editor, cx), ["Doc"]);
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(texts(&editor, cx).len(), 5);
}

#[gpui::test]
fn copy_selected_blocks_as_markdown(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\n- [ ] task\nplain"]);
    focus_block(&editor, cx, 1, 0);
    cx.simulate_keystrokes("escape shift-down cmd-c");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("- [ ] task\nplain"));
}

#[gpui::test]
fn enter_at_start_of_heading_keeps_the_heading(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nbody"]);
    focus_block(&editor, cx, 0, 0);
    cx.simulate_keystrokes("enter");
    editor.read_with(cx, |editor, _| {
        let blocks = &editor.blocks.doc.blocks;
        assert!(matches!(blocks[0].kind, BlockKind::Paragraph { .. }));
        assert!(matches!(
            blocks[1].kind,
            BlockKind::Heading { level: 1, .. }
        ));
        assert_eq!(blocks[1].plain_text(), "Doc");
    });
}

#[gpui::test]
fn forward_delete_joins_the_next_block(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nfoo\nbar"]);
    focus_block(&editor, cx, 1, 3);
    cx.simulate_keystrokes("delete");
    assert_eq!(texts(&editor, cx), ["Doc", "foobar"]);
}

#[gpui::test]
fn tab_in_a_paragraph_does_not_insert_spaces(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nplain"]);
    focus_block(&editor, cx, 1, 0);
    cx.simulate_keystrokes("tab");
    assert_eq!(texts(&editor, cx), ["Doc", "plain"]);
}

#[gpui::test]
fn ctrl_d_is_not_duplicate_on_macos(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none"]);
    focus_block(&editor, cx, 1, 0);
    cx.simulate_keystrokes("cmd-d");
    assert_eq!(texts(&editor, cx), ["Doc", "one", "one"]);
    if cfg!(target_os = "macos") {
        cx.simulate_keystrokes("ctrl-d");
        assert_eq!(texts(&editor, cx).len(), 3);
    }
}

#[gpui::test]
fn select_all_twice_selects_every_block(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none\ntwo"]);
    focus_block(&editor, cx, 1, 0);
    cx.simulate_keystrokes("cmd-a");
    let after_first = editor.read_with(cx, |editor, _| editor.blocks.selected_blocks.len());
    assert_eq!(after_first, 0, "first Cmd+A selects the text of the block");
    cx.simulate_keystrokes("cmd-a");
    let after_second = editor.read_with(cx, |editor, _| editor.blocks.selected_blocks.len());
    assert_eq!(after_second, 3);
}

#[gpui::test]
fn quick_switcher_opens_notes_and_history_goes_back(cx: &mut TestAppContext) {
    let (editor, cx, ids) = setup(cx, &["# Alpha\nfirst", "# Beta\nsecond"]);
    focus_block(&editor, cx, 1, 0);
    cx.simulate_keystrokes("cmd-o");
    let open = editor.read_with(cx, |editor, _| {
        editor
            .palette
            .as_ref()
            .map(|palette| palette.mode == PaletteMode::Notes)
    });
    assert_eq!(open, Some(true));
    cx.simulate_input("bet");
    cx.simulate_keystrokes("enter");
    let current = editor.read_with(cx, |editor, _| editor.state.note.as_ref().map(|n| n.id));
    assert_eq!(current, Some(ids[1]));
    assert!(editor.read_with(cx, |editor, _| editor.palette.is_none()));

    cx.simulate_keystrokes("cmd-[");
    let back = editor.read_with(cx, |editor, _| editor.state.note.as_ref().map(|n| n.id));
    assert_eq!(back, Some(ids[0]));
    cx.simulate_keystrokes("cmd-]");
    let forward = editor.read_with(cx, |editor, _| editor.state.note.as_ref().map(|n| n.id));
    assert_eq!(forward, Some(ids[1]));
}

#[gpui::test]
fn quick_switcher_creates_missing_notes(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Alpha\nfirst"]);
    cx.simulate_keystrokes("cmd-o");
    cx.simulate_input("Fresh idea");
    cx.simulate_keystrokes("up enter");
    let title = editor.read_with(cx, |editor, _| {
        editor.state.note.as_ref().map(|note| note.title.clone())
    });
    assert_eq!(title.as_deref(), Some("Fresh idea"));
}

#[gpui::test]
fn cmd_k_links_the_selection_to_a_note(cx: &mut TestAppContext) {
    let (editor, cx, ids) = setup(cx, &["# Alpha\nsee beta", "# Beta\nsecond"]);
    focus_block(&editor, cx, 1, 8);
    cx.simulate_keystrokes("shift-alt-left cmd-k");
    let mode = editor.read_with(cx, |editor, _| {
        editor.palette.as_ref().map(|p| p.mode.clone())
    });
    assert!(matches!(mode, Some(PaletteMode::Link { .. })), "{mode:?}");
    cx.simulate_input("Beta");
    cx.simulate_keystrokes("enter");
    editor.read_with(cx, |editor, _| {
        let runs = editor.blocks.doc.blocks[1].runs().unwrap();
        let link = runs.iter().find(|run| run.text == "beta").unwrap();
        assert_eq!(
            link.marks.link.as_deref(),
            Some(format!("dendrite:{}", ids[1].0).as_str())
        );
    });
}

#[gpui::test]
fn command_palette_toggles_the_sidebar(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Alpha"]);
    let before = editor.read_with(cx, |editor, _| editor.sidebar);
    cx.simulate_keystrokes("cmd-p");
    cx.simulate_input("toggle sidebar");
    cx.simulate_keystrokes("enter");
    assert_eq!(editor.read_with(cx, |editor, _| editor.sidebar), !before);
    cx.simulate_keystrokes("cmd-\\");
    assert_eq!(editor.read_with(cx, |editor, _| editor.sidebar), before);
}

#[gpui::test]
fn typing_double_brackets_links_a_note_like_obsidian(cx: &mut TestAppContext) {
    let (editor, cx, ids) = setup(cx, &["# Alpha\nsee", "# Beta\nsecond"]);
    focus_block(&editor, cx, 1, 3);
    cx.simulate_input(" [[Bet");
    let picker = editor.read_with(cx, |editor, _| editor.links.as_ref().map(Vec::len));
    assert_eq!(picker, Some(1));
    cx.simulate_keystrokes("enter");
    editor.read_with(cx, |editor, _| {
        let block = &editor.blocks.doc.blocks[1];
        assert_eq!(block.plain_text(), "see Beta ");
        let link = block
            .runs()
            .unwrap()
            .iter()
            .find(|run| run.text == "Beta")
            .unwrap();
        assert_eq!(
            link.marks.link.as_deref(),
            Some(format!("dendrite:{}", ids[1].0).as_str())
        );
    });
}

#[gpui::test]
fn trash_restores_a_deleted_note(cx: &mut TestAppContext) {
    let (editor, cx, ids) = setup(cx, &["# Alpha\nkeep", "# Beta\nsecond"]);
    editor.update_in(cx, |editor, window, cx| {
        editor.move_note_to_trash(ids[0], window, cx);
    });
    assert!(editor.read_with(cx, |editor, _| !editor.state.note_exists(ids[0])));
    cx.simulate_keystrokes("cmd-p");
    cx.simulate_input("open trash");
    cx.simulate_keystrokes("enter");
    assert!(editor.read_with(cx, |editor, _| editor.trash_open));
    editor.update_in(cx, |editor, window, cx| {
        editor.state.restore_note(ids[0]).unwrap();
        editor.navigate_to(ids[0], true, window, cx);
    });
    let current = editor.read_with(cx, |editor, _| editor.state.note.as_ref().map(|n| n.id));
    assert_eq!(current, Some(ids[0]));
    assert!(editor.read_with(cx, |editor, _| !editor.trash_open));
}

#[gpui::test]
fn typing_a_closed_wikilink_converts_it_to_a_link(cx: &mut TestAppContext) {
    let (editor, cx, ids) = setup(cx, &["# Alpha\nsee", "# Beta\nsecond"]);
    focus_block(&editor, cx, 1, 3);
    cx.simulate_input(" [[Beta]] now");
    editor.read_with(cx, |editor, _| {
        let block = &editor.blocks.doc.blocks[1];
        assert_eq!(block.plain_text(), "see Beta now");
        let link = block
            .runs()
            .unwrap()
            .iter()
            .find(|run| run.text == "Beta")
            .unwrap();
        assert_eq!(
            link.marks.link.as_deref(),
            Some(format!("dendrite:{}", ids[1].0).as_str())
        );
    });
}

#[gpui::test]
fn appearance_choice_applies_and_persists(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nbody"]);
    editor.update_in(cx, |editor, window, cx| {
        editor.set_theme(theme::ThemePreference::Dark, window, cx);
    });
    assert_eq!(theme::preference(), theme::ThemePreference::Dark);
    assert!(theme::is_dark());
    let saved = editor.read_with(cx, |editor, _| editor.state.ui_setting("ui_state").unwrap());
    assert!(saved.unwrap_or_default().contains("\"dark\""));
    editor.update_in(cx, |editor, window, cx| {
        editor.set_theme(theme::ThemePreference::System, window, cx);
    });
    assert_eq!(theme::preference(), theme::ThemePreference::System);
}

#[gpui::test]
fn typing_markdown_markers_formats_inline_and_undo_restores_them(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nx"]);
    focus_block(&editor, cx, 1, 1);
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("make **bold** text");
    editor.read_with(cx, |editor, _| {
        let runs = editor.blocks.doc.blocks[1].runs().unwrap().to_vec();
        assert_eq!(notes_domain::runs_plain_text(&runs), "make bold text");
        let bold: Vec<_> = runs.iter().filter(|r| r.marks.bold).collect();
        assert_eq!(bold.len(), 1);
        assert_eq!(bold[0].text, "bold");
    });
    // Undo right after the autoformat brings the literal markers back.
    cx.simulate_input(" **again**");
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(texts(&editor, cx)[1], "make bold text **again**");
}

#[gpui::test]
fn fence_and_enter_opens_a_code_block(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nx"]);
    focus_block(&editor, cx, 1, 1);
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("```rust");
    cx.simulate_keystrokes("enter");
    editor.read_with(cx, |editor, _| match &editor.blocks.doc.blocks[1].kind {
        BlockKind::Code { language, code } => {
            assert_eq!(language, "rust");
            assert!(code.is_empty());
        }
        other => panic!("expected code block, got {other:?}"),
    });
}

#[gpui::test]
fn cmd_enter_toggles_a_todo(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\n- [ ] task"]);
    focus_block(&editor, cx, 1, 2);
    cx.simulate_keystrokes("cmd-enter");
    let checked = |editor: &Entity<Editor>, cx: &mut VisualTestContext| {
        editor.read_with(cx, |editor, _| {
            matches!(
                editor.blocks.doc.blocks[1].kind,
                BlockKind::Checklist { checked: true, .. }
            )
        })
    };
    assert!(checked(&editor, cx));
    assert_eq!(texts(&editor, cx), ["Doc", "task"]);
    cx.simulate_keystrokes("cmd-enter");
    assert!(!checked(&editor, cx));
}

#[gpui::test]
fn markdown_shortcuts_also_work_inside_list_items(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\n- item"]);
    focus_block(&editor, cx, 1, 0);
    cx.simulate_input("[] ");
    editor.read_with(cx, |editor, _| {
        assert!(matches!(
            editor.blocks.doc.blocks[1].kind,
            BlockKind::Checklist { checked: false, .. }
        ));
    });
    assert_eq!(texts(&editor, cx), ["Doc", "item"]);
}

#[gpui::test]
fn strikethrough_and_highlight_shortcuts_toggle_marks(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nword"]);
    focus_block(&editor, cx, 1, 4);
    cx.simulate_keystrokes("shift-left shift-left cmd-shift-s cmd-shift-h");
    let marks = |editor: &Entity<Editor>, cx: &mut VisualTestContext| {
        editor.read_with(cx, |editor, _| {
            let runs = editor.blocks.doc.blocks[1].runs().unwrap().to_vec();
            let last = runs.last().unwrap().clone();
            (
                last.text,
                last.marks.strikethrough,
                last.marks.background.is_some(),
            )
        })
    };
    assert_eq!(marks(&editor, cx), ("rd".to_owned(), true, true));
    cx.simulate_keystrokes("cmd-shift-h");
    assert_eq!(marks(&editor, cx), ("rd".to_owned(), true, false));
}

#[gpui::test]
fn pasting_a_url_over_selected_text_links_it(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nsee docs"]);
    focus_block(&editor, cx, 1, 8);
    cx.simulate_keystrokes("shift-left shift-left shift-left shift-left");
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "https://example.com".to_owned(),
    ));
    cx.simulate_keystrokes("cmd-v");
    editor.read_with(cx, |editor, _| {
        let runs = editor.blocks.doc.blocks[1].runs().unwrap().to_vec();
        assert_eq!(notes_domain::runs_plain_text(&runs), "see docs");
        assert_eq!(runs[1].text, "docs");
        assert_eq!(runs[1].marks.link.as_deref(), Some("https://example.com"));
    });
}

#[gpui::test]
fn pasting_several_lines_creates_blocks(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nx"]);
    focus_block(&editor, cx, 1, 1);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("a\nb".to_owned()));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(texts(&editor, cx), ["Doc", "xa", "b"]);
}

#[gpui::test]
fn arrow_keys_keep_the_caret_column_across_blocks(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nabcdefgh\nab\nabcdefgh"]);
    focus_block(&editor, cx, 1, 5);
    let caret = |editor: &Entity<Editor>, cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| {
            let focused = editor.blocks.focused_block.unwrap();
            let index = editor.blocks.doc.index_of(focused).unwrap();
            (index, editor.blocks.active_input.read(cx).cursor())
        })
    };
    cx.simulate_keystrokes("down");
    assert_eq!(caret(&editor, cx), (2, 2), "short line: caret at its end");
    cx.simulate_keystrokes("down");
    let (index, column) = caret(&editor, cx);
    assert_eq!(index, 3);
    assert!(
        (4..=6).contains(&column),
        "goal column restored, got {column}"
    );
}

#[gpui::test]
fn slash_after_text_inserts_the_block_below(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nhello"]);
    focus_block(&editor, cx, 1, 5);
    cx.simulate_input(" /h2");
    assert!(editor.read_with(cx, |editor, _| editor.blocks.slash_menu.is_some()));
    cx.simulate_keystrokes("enter");
    assert_eq!(texts(&editor, cx), ["Doc", "hello", ""]);
    editor.read_with(cx, |editor, _| {
        assert!(matches!(
            editor.blocks.doc.blocks[2].kind,
            BlockKind::Heading { level: 2, .. }
        ));
        assert_eq!(
            editor.blocks.focused_block,
            Some(editor.blocks.doc.blocks[2].id)
        );
    });
}

#[gpui::test]
fn escape_closes_the_slash_menu_for_good(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nx"]);
    focus_block(&editor, cx, 1, 1);
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("/da");
    assert!(editor.read_with(cx, |editor, _| editor.blocks.slash_menu.is_some()));
    cx.simulate_keystrokes("escape");
    cx.simulate_input("te");
    assert!(editor.read_with(cx, |editor, _| editor.blocks.slash_menu.is_none()));
    cx.simulate_keystrokes("enter");
    assert_eq!(texts(&editor, cx), ["Doc", "/date", ""]);
}

#[gpui::test]
fn cmd_alt_digits_turn_blocks_into_other_types(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none\ntwo"]);
    focus_block(&editor, cx, 1, 1);
    cx.simulate_keystrokes("cmd-alt-2");
    let kinds = |editor: &Entity<Editor>, cx: &mut VisualTestContext| {
        editor.read_with(cx, |editor, _| {
            editor.blocks.doc.blocks[1..]
                .iter()
                .map(|b| b.kind.clone())
                .collect::<Vec<_>>()
        })
    };
    assert!(matches!(
        kinds(&editor, cx)[0],
        BlockKind::Heading { level: 2, .. }
    ));
    assert_eq!(texts(&editor, cx), ["Doc", "one", "two"]);
    // Works on a block selection too.
    cx.simulate_keystrokes("escape shift-down cmd-alt-4");
    assert!(
        kinds(&editor, cx)
            .iter()
            .all(|k| matches!(k, BlockKind::Checklist { .. }))
    );
}

#[gpui::test]
fn typing_an_obsidian_callout_marker_creates_a_callout(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nx"]);
    focus_block(&editor, cx, 1, 1);
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("> [!warning] careful");
    editor.read_with(cx, |editor, _| match &editor.blocks.doc.blocks[1].kind {
        BlockKind::Callout { callout, .. } => assert_eq!(callout, "warning"),
        other => panic!("expected callout, got {other:?}"),
    });
    assert_eq!(texts(&editor, cx), ["Doc", "careful"]);
}

#[gpui::test]
fn shift_arrows_past_the_block_edge_select_whole_blocks(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none\ntwo\nthree"]);
    focus_block(&editor, cx, 2, 1);
    // First Shift+Up selects text to the start of "two"; the next one selects blocks.
    cx.simulate_keystrokes("shift-up");
    assert!(editor.read_with(cx, |editor, _| editor.blocks.selected_blocks.is_empty()));
    cx.simulate_keystrokes("shift-up");
    let selected = editor.read_with(cx, |editor, _| editor.blocks.ordered_selection().len());
    assert_eq!(selected, 2, "\"one\" and \"two\" are selected as blocks");
    cx.simulate_keystrokes("shift-up");
    let selected = editor.read_with(cx, |editor, _| editor.blocks.ordered_selection().len());
    assert_eq!(selected, 3);
}

fn stack_pr(number: u64, base: &str, head: &str) -> notes_context::PrFacts {
    notes_context::PrFacts {
        repo: "a/b".into(),
        number,
        title: format!("PR {number}"),
        url: String::new(),
        state: notes_context::PrState::Open,
        is_draft: false,
        base_ref: base.into(),
        head_ref: head.into(),
        review: None,
        checks: notes_context::CheckState::Unknown,
        mergeable: None,
        is_cross_repo: false,
        source: "test".into(),
    }
}

#[gpui::test]
fn stack_claim_reorders_pr_items_with_their_children_and_undoes(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(
        cx,
        &[
            "# Train\nRepo: a/b\nPRs ordenados por stack:\n- #3 tip\n- #1 base\n  - base detail\n- #2 middle\nafter",
        ],
    );
    let claim_id = editor.update_in(cx, |editor, window, cx| {
        for facts in [
            stack_pr(1, "main", "f1"),
            stack_pr(2, "f1", "f2"),
            stack_pr(3, "f2", "f3"),
        ] {
            editor
                .context
                .facts
                .insert(facts.key(), (facts, notes_context::now_ms()));
        }
        editor.context.note = None;
        editor.sync_context(window, cx);
        let ctx = editor.context.note.as_ref().unwrap();
        assert_eq!(
            ctx.claims.len(),
            1,
            "stack claim detected from the intro sentence"
        );
        let claim = &ctx.claims[0];
        let check = &ctx.checks[&claim.id];
        assert!(!check.ordered);
        assert_eq!(ctx.stacks["gh-pr:a/b#3"].position, 3);
        assert!(editor.context_sidecar().unwrap()["claims"][0]["items"].is_array());
        claim.id.clone()
    });
    let before = texts(&editor, cx);
    editor.update_in(cx, |editor, window, cx| {
        editor.reorder_by_stack(&claim_id, window, cx);
    });
    cx.run_until_parked();
    let after = texts(&editor, cx);
    let list: Vec<&str> = after
        .iter()
        .map(String::as_str)
        .filter(|t| t.starts_with('#') || t.contains("detail"))
        .collect();
    // `#3, #1, #2` already leads with the tip, so the closest stack order is tip-first;
    // the nested detail travels with its PR.
    assert_eq!(
        list,
        ["#3 tip", "#2 middle", "#1 base", "base detail"],
        "{after:?}"
    );
    assert_eq!(after.last().map(String::as_str), Some("after"));
    editor.update_in(cx, |editor, window, cx| {
        editor.sync_context(window, cx);
        let ctx = editor.context.note.as_ref().unwrap();
        assert!(ctx.checks.values().all(|c| c.ordered));
    });
    focus_block(&editor, cx, 0, 0);
    cx.simulate_keystrokes("escape cmd-z");
    assert_eq!(texts(&editor, cx), before);
}

/// A valid 1×1 RGBA PNG.
const PNG_1X1: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64, 0xf8, 0xcf, 0x50,
    0x0f, 0x00, 0x03, 0x86, 0x01, 0x80, 0x5a, 0x34, 0x7d, 0x6b, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn image_widths(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<Option<u8>> {
    editor.read_with(cx, |editor, _| {
        editor
            .blocks
            .doc
            .blocks
            .iter()
            .filter_map(|block| match block.kind {
                BlockKind::Image { width_pct, .. } => Some(width_pct),
                _ => None,
            })
            .collect()
    })
}

#[gpui::test]
fn pasting_an_image_stores_the_original_bytes_and_inserts_an_image_block(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nabove"]);
    focus_block(&editor, cx, 1, 5);
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, PNG_1X1.to_vec());
    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
    cx.simulate_keystrokes("cmd-v");
    editor.read_with(cx, |editor, _| {
        let kinds = &editor.blocks.doc.blocks;
        assert_eq!(kinds.len(), 4, "heading, text, image, new paragraph");
        let BlockKind::Image { asset, format, .. } = &kinds[2].kind else {
            panic!("expected an image block, got {:?}", kinds[2].kind);
        };
        assert_eq!(format, "png");
        let stored = editor.state.image_asset(asset).unwrap().unwrap();
        assert_eq!(stored.bytes, PNG_1X1, "stored without re-encoding");
        assert!(kinds[3].is_text_block() && kinds[3].plain_text().is_empty());
        assert_eq!(editor.blocks.focused_block, Some(kinds[3].id));
    });
    cx.simulate_keystrokes("cmd-z");
    assert_eq!(texts(&editor, cx), ["Doc", "above"]);
}

struct FakeOcr;

impl notes_ocr::OcrEngine for FakeOcr {
    fn id(&self) -> &'static str {
        "fake"
    }

    fn recognize(&self, _: &[u8]) -> Result<notes_ocr::ImageText, notes_ocr::OcrError> {
        Ok(notes_ocr::ImageText::new(
            "fake",
            vec![notes_ocr::TextRegion {
                text: "Vena porta".into(),
                bbox: [0.6, 0.4, 0.2, 0.1],
                confidence: 0.95,
            }],
        ))
    }
}

#[gpui::test]
fn text_recognized_in_a_pasted_image_reaches_the_ai_context(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\n"]);
    editor.update_in(cx, |editor, window, cx| {
        editor.image_text.engine = Some(std::sync::Arc::new(FakeOcr));
        let anchor = editor.blocks.doc.blocks.last().map(|b| b.id);
        editor.insert_images(
            vec![(PNG_1X1.to_vec(), "lámina".into())],
            anchor,
            window,
            cx,
        );
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        let note_id = editor.state.note.as_ref().unwrap().id;
        assert!(!editor.ai_context_pending(note_id));
        let sidecar = editor.ai_sidecar().expect("image text in the sidecar");
        let image = &sidecar["images"][0];
        assert_eq!(image["text"], "Vena porta");
        assert_eq!(image["alt"], "lámina");
        assert_eq!(image["line"], 1);
        assert_eq!(image["regions"][0]["box"][0], 0.6);
        // Cached by content hash, so the next session reads it without recognizing again.
        let BlockKind::Image { asset, .. } = &editor.blocks.doc.blocks[1].kind else {
            panic!("expected the image block");
        };
        assert_eq!(
            editor
                .state
                .image_text(asset)
                .unwrap()
                .unwrap()
                .plain_text(),
            "Vena porta"
        );
    });
}

#[gpui::test]
fn image_resize_commits_one_undoable_width_change(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\n"]);
    editor.update_in(cx, |editor, window, cx| {
        let anchor = editor.blocks.doc.blocks.last().map(|b| b.id);
        editor.insert_images(vec![(PNG_1X1.to_vec(), "ecg".into())], anchor, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(image_widths(&editor, cx), [None]);
    editor.update_in(cx, |editor, window, cx| {
        let id = editor
            .blocks
            .doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Image { .. }))
            .unwrap()
            .id;
        // Live drag values are previewed only; mouse up commits the last one.
        editor.blocks.image_resize = Some((id, 70));
        editor.blocks.image_resize = Some((id, 45));
        editor.finish_image_resize(window, cx);
        assert!(editor.blocks.doc.to_markdown().contains("#w=45)"));
    });
    assert_eq!(image_widths(&editor, cx), [Some(45)]);
    editor.update_in(cx, |editor, window, cx| editor.undo_blocks(window, cx));
    assert_eq!(image_widths(&editor, cx), [None]);
}

#[gpui::test]
fn slash_image_is_offered_under_spanish_and_english_names(cx: &mut TestAppContext) {
    let _ = cx;
    for query in ["image", "imagen", "img", "photo"] {
        let menu = super::block_editor::SlashMenuState {
            block_id: notes_domain::BlockId::new(),
            query: query.into(),
            selected: 0,
            start: 0,
        };
        assert_eq!(
            menu.filtered().first().map(|c| c.id),
            Some("image"),
            "{query}"
        );
    }
}

/// Lines of every unfocused text block, as (block index, line count) from the last frame.
fn rendered_line_counts(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<(usize, f32)> {
    editor.read_with(cx, |editor, _| {
        let layouts = editor.blocks.text_layouts.borrow();
        editor
            .blocks
            .doc
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| Some((index, layouts.get(&block.id)?)))
            .flat_map(|(index, lines)| {
                lines.iter().map(move |(_, layout, _)| {
                    (index, layout.bounds().size.height / layout.line_height())
                })
            })
            .collect()
    })
}

#[gpui::test]
fn a_calculation_pill_never_squeezes_its_line_into_a_column(cx: &mut TestAppContext) {
    use notes_domain::{CompiledInlineCalc, InlineCalcKind, ProactiveAnalysis};
    let markdown = "Costos fijos\nServidor: 120\nDominio: 15\nMonitoreo: 35";
    let (editor, cx, _) = setup(cx, &[markdown]);
    focus_block(&editor, cx, 1, 0);
    editor.update(cx, |editor, cx| {
        let markdown = editor.state.note.as_ref().unwrap().markdown.clone();
        editor.install_analysis(
            &markdown,
            ProactiveAnalysis {
                inline_calcs: vec![CompiledInlineCalc {
                    line: 0,
                    kind: InlineCalcKind::Equality,
                    formula: "120 + 15 + 35".into(),
                    display: "170".into(),
                    value: Some(170.0),
                    extraction_rules: vec![],
                    expr: None,
                }],
                suggestions: vec![],
            },
        );
        cx.notify();
    });
    cx.run_until_parked();
    let counts = rendered_line_counts(&editor, cx);
    assert!(!counts.is_empty());
    for (index, lines) in counts {
        assert!(lines <= 1.0, "block {index} wrapped into {lines} lines");
    }
    // The section sum leaves the "Costos fijos" label for its last addend and sits right after
    // that text instead of at the far edge of the line.
    assert!(cx.debug_bounds("calc-pill-0").is_none());
    let pill = cx
        .debug_bounds("calc-pill-3")
        .expect("pill on 'Monitoreo: 35'");
    let text = editor.read_with(cx, |editor, _| {
        let id = editor.blocks.doc.blocks[3].id;
        editor.blocks.text_layouts.borrow()[&id][0].1.bounds()
    });
    let gap = pill.origin.x - text.right();
    assert!(
        gap >= gpui::px(0.) && gap < gpui::px(24.),
        "pill is {gap:?} from its text"
    );
    assert!(pill.origin.y < text.bottom(), "pill dropped below its line");
    let row = |cx: &mut VisualTestContext, index| cx.debug_bounds(index).unwrap().size.height;
    assert_eq!(
        row(cx, "block-row-3"),
        row(cx, "block-row-2"),
        "the pill makes its row taller"
    );
}

#[gpui::test]
fn a_long_annotated_line_still_wraps_inside_the_editor(cx: &mut TestAppContext) {
    let long = format!("{} 2 + 3 =", "palabra ".repeat(60));
    let markdown = format!("Intro\n{long}");
    let (editor, cx, _) = setup(cx, &[&markdown]);
    focus_block(&editor, cx, 0, 0);
    editor.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let (lines, layout_width) = editor.read_with(cx, |editor, _| {
        let id = editor.blocks.doc.blocks[1].id;
        let layouts = editor.blocks.text_layouts.borrow();
        let (_, layout, _) = &layouts[&id][0];
        let bounds = layout.bounds();
        (bounds.size.height / layout.line_height(), bounds.size.width)
    });
    let viewport = cx.update(|window, _| window.viewport_size().width);
    assert!(lines > 1.0, "long line did not wrap ({lines} lines)");
    assert!(
        layout_width < viewport,
        "{layout_width:?} overflows {viewport:?}"
    );
}

#[gpui::test]
fn a_pill_shows_only_the_result_until_clicked(cx: &mut TestAppContext) {
    use notes_domain::{CompiledInlineCalc, InlineCalcKind, ProactiveAnalysis};
    let (editor, cx, _) = setup(
        cx,
        &["Costos fijos\nServidor: 120\nDominio: 15\nMonitoreo: 35"],
    );
    focus_block(&editor, cx, 1, 0);
    editor.update(cx, |editor, cx| {
        let markdown = editor.state.note.as_ref().unwrap().markdown.clone();
        editor.install_analysis(
            &markdown,
            ProactiveAnalysis {
                inline_calcs: vec![CompiledInlineCalc {
                    line: 0,
                    kind: InlineCalcKind::Equality,
                    formula: "120 + 15 + 35".into(),
                    display: "170".into(),
                    value: Some(170.0),
                    extraction_rules: vec![],
                    expr: None,
                }],
                suggestions: vec![],
            },
        );
        cx.notify();
    });
    cx.run_until_parked();
    let label = |editor: &Entity<Editor>, cx: &mut VisualTestContext| {
        editor.read_with(cx, |editor, _| {
            let rows = &editor.annotation_cache.as_ref().unwrap().rows;
            let row = rows.iter().find(|cached| cached.row.line == 3).unwrap();
            let parts = editor.pill_parts(&row.row);
            match parts.expression {
                Some(expression) => format!("{expression} {}", parts.label),
                None => parts.label,
            }
        })
    };
    // The section sum reads as a total on its last addend, not "Monitoreo: 35 = 170".
    assert_eq!(label(&editor, cx), "Σ 170");
    let collapsed = cx.debug_bounds("calc-pill-3").unwrap();
    cx.simulate_click(collapsed.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let revealed = cx.debug_bounds("calc-pill-3").unwrap();
    assert!(
        revealed.size.width > collapsed.size.width * 2.,
        "clicking reveals the formula: {collapsed:?} -> {revealed:?}"
    );
    assert_eq!(label(&editor, cx), "120 + 15 + 35 = 170");
    cx.simulate_click(revealed.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let hidden = cx.debug_bounds("calc-pill-3").unwrap();
    assert_eq!(
        hidden.size.width, collapsed.size.width,
        "a second click hides it"
    );
}

/// Window-space bounds of an unfocused block's first text line.
fn text_bounds(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    index: usize,
) -> gpui::Bounds<gpui::Pixels> {
    editor.read_with(cx, |editor, _| {
        let id = editor.blocks.doc.blocks[index].id;
        editor.blocks.text_layouts.borrow()[&id][0].1.bounds()
    })
}

#[gpui::test]
fn dragging_across_blocks_selects_them(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none\ntwo\nthree\nfour"]);
    focus_block(&editor, cx, 0, 0);
    let left = gpui::Modifiers::none();
    let start = text_bounds(&editor, cx, 1);
    let start = gpui::point(start.origin.x + gpui::px(2.), start.center().y);
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, left);
    let end = cx.debug_bounds("block-row-3").unwrap().center();
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, left);
    cx.run_until_parked();
    let selected = |editor: &Entity<Editor>, cx: &mut VisualTestContext| {
        editor.read_with(cx, |editor, _| {
            editor
                .blocks
                .ordered_selection()
                .iter()
                .map(|id| editor.blocks.doc.index_of(*id).unwrap())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(selected(&editor, cx), [1, 2, 3]);
    // Moving back up shrinks the range to the origin block.
    let back = cx.debug_bounds("block-row-1").unwrap().center();
    cx.simulate_mouse_move(back, gpui::MouseButton::Left, left);
    assert_eq!(selected(&editor, cx), [1]);
    let up = cx.debug_bounds("block-row-0").unwrap().center();
    cx.simulate_mouse_move(up, gpui::MouseButton::Left, left);
    cx.simulate_mouse_up(up, gpui::MouseButton::Left, left);
    cx.run_until_parked();
    assert_eq!(
        selected(&editor, cx),
        [0, 1],
        "the selection outlives the release"
    );
    // Keys now act on whole blocks.
    cx.simulate_keystrokes("backspace");
    assert_eq!(texts(&editor, cx), ["two", "three", "four"]);
}

#[gpui::test]
fn dragging_inside_an_unfocused_block_selects_its_text(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nhello world\nafter"]);
    focus_block(&editor, cx, 0, 0);
    let left = gpui::Modifiers::none();
    let text = text_bounds(&editor, cx, 1);
    let start = gpui::point(text.origin.x, text.center().y);
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, left);
    let mid = gpui::point(text.origin.x + gpui::px(30.), text.center().y);
    cx.simulate_mouse_move(mid, gpui::MouseButton::Left, left);
    let painted = editor.read_with(cx, |editor, _| {
        let id = editor.blocks.doc.blocks[1].id;
        editor
            .blocks
            .pointer_drag
            .and_then(|drag| drag.text_selection(id))
    });
    assert!(
        painted
            .as_ref()
            .is_some_and(|range| range.start == 0 && !range.is_empty()),
        "the dragged range is painted while the button is held: {painted:?}"
    );
    let end = gpui::point(text.right() - gpui::px(1.), text.center().y);
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, left);
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, left);
    cx.run_until_parked();
    let (focused, selected) = editor.update_in(cx, |editor, window, cx| {
        let focused = editor.blocks.focused_block == Some(editor.blocks.doc.blocks[1].id);
        let selected = editor.blocks.active_input.update(cx, |input, cx| {
            let range = input.selected_text_range(false, window, cx).unwrap().range;
            input.value()[range].to_string()
        });
        (focused, selected)
    });
    assert!(focused, "releasing focuses the block");
    assert_eq!(selected, "hello world");
    assert_eq!(texts(&editor, cx), ["Doc", "hello world", "after"]);
    // Typing replaces the selection, like in any editor.
    cx.simulate_input("bye");
    assert_eq!(texts(&editor, cx), ["Doc", "bye", "after"]);
}

#[gpui::test]
fn a_click_on_an_unfocused_block_still_places_the_caret(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\nhello world"]);
    focus_block(&editor, cx, 0, 0);
    let text = text_bounds(&editor, cx, 1);
    cx.simulate_click(
        gpui::point(text.origin.x, text.center().y),
        gpui::Modifiers::none(),
    );
    cx.simulate_input("X");
    assert_eq!(texts(&editor, cx), ["Doc", "Xhello world"]);
    assert!(editor.read_with(cx, |editor, _| editor.blocks.pointer_drag.is_none()));
}

#[gpui::test]
fn dragging_out_of_the_edited_block_switches_to_block_selection(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Doc\none\ntwo\nthree"]);
    focus_block(&editor, cx, 1, 0);
    let left = gpui::Modifiers::none();
    let start = cx.debug_bounds("block-row-1").unwrap().center();
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, left);
    let end = cx.debug_bounds("block-row-2").unwrap().center();
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, left);
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, left);
    cx.run_until_parked();
    let (selected, editing) = editor.update_in(cx, |editor, window, cx| {
        let selected = editor.blocks.ordered_selection().len();
        let editing = editor
            .blocks
            .active_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        (selected, editing)
    });
    assert_eq!(selected, 2);
    assert!(!editing, "the input lets go so keys act on the blocks");
}

#[gpui::test]
fn context_refresh_wakes_when_the_oldest_open_fact_expires(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(cx, &["# Status\nRepo: a/b\n- #1 open\n- #2 merged"]);
    editor.update_in(cx, |editor, window, cx| {
        editor.context.note = None;
        editor.sync_context(window, cx);
        assert_eq!(
            editor.next_refresh_in_ms(),
            None,
            "no facts yet: nothing to refresh"
        );

        let ttl = editor.ttl_ms();
        let now = notes_context::now_ms();
        let open = stack_pr(1, "main", "f1");
        let mut merged = stack_pr(2, "f1", "f2");
        merged.state = notes_context::PrState::Merged;
        // The merged PR is older, but it is final: only the open one sets the timer.
        editor
            .context
            .facts
            .insert(merged.key(), (merged, now - ttl));
        editor
            .context
            .facts
            .insert(open.key(), (open, now - ttl / 2));
        let next = editor.next_refresh_in_ms().unwrap();
        assert!(
            (ttl / 2 - 1000..=ttl / 2).contains(&next),
            "{next} vs ttl {ttl}"
        );

        let note_id = editor.context.note.as_ref().unwrap().note_id;
        editor.context.paused.insert(note_id);
        assert_eq!(
            editor.next_refresh_in_ms(),
            None,
            "paused notes never refresh"
        );
    });
}

#[gpui::test]
fn rest_refresh_stays_within_the_hourly_budget_and_due_facts_coalesce(cx: &mut TestAppContext) {
    let items: String = (1..=40).map(|n| format!("- #{n}\n")).collect();
    let (editor, cx, _) = setup(cx, &[&format!("# Train\nRepo: a/b\n{items}")]);
    editor.update_in(cx, |editor, window, cx| {
        editor.context.note = None;
        editor.sync_context(window, cx);
        let rest = notes_context::manifest::GITHUB_PR_REST;
        let now = notes_context::now_ms();

        // A couple of REST-backed PRs keep the provider's own TTL (600 s)...
        for n in 1..=2 {
            let mut pr = stack_pr(n, "main", &format!("f{n}"));
            pr.source = rest.into();
            editor.context.facts.insert(pr.key(), (pr, now));
        }
        assert_eq!(editor.fact_ttl_ms(rest), 600_000);
        // ...forty of them would need 240 requests an hour at that pace: stretch to hourly.
        for n in 3..=40 {
            let mut pr = stack_pr(n, "main", &format!("f{n}"));
            pr.source = rest.into();
            editor.context.facts.insert(pr.key(), (pr, now));
        }
        assert_eq!(editor.fact_ttl_ms(rest), 3_600_000);
        assert_eq!(
            editor.fact_ttl_ms("github_pr"),
            editor.ttl_ms(),
            "gh is not budgeted"
        );

        // Due within a minute of the TTL: refreshed with the round that is happening anyway.
        let ttl = editor.ttl_ms();
        assert!(editor.is_due("github_pr", now - ttl + 30_000, now));
        assert!(!editor.is_due("github_pr", now - ttl + 120_000, now));
    });
}

fn long_note(paragraphs: usize) -> String {
    let mut md = String::from("# Long");
    for i in 0..paragraphs {
        md.push_str(&format!(
            "\nParagraph {i} with enough words to wrap a little"
        ));
    }
    md
}

#[gpui::test]
fn long_notes_only_build_rows_near_the_viewport(cx: &mut TestAppContext) {
    let md = long_note(400);
    let (editor, cx, _) = setup(cx, &[md.as_str()]);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
    cx.run_until_parked();
    let built = editor.read_with(cx, |editor, _| editor.blocks.text_layouts.borrow().len());
    assert!(
        built > 0 && built < 100,
        "only rows around the viewport are rendered, got {built} of 401"
    );
}

#[gpui::test]
fn focused_row_keeps_typing_after_it_is_scrolled_out_of_view(cx: &mut TestAppContext) {
    let md = long_note(400);
    let (editor, cx, _) = setup(cx, &[md.as_str()]);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
    focus_block(&editor, cx, 1, 0);
    editor.update(cx, |editor, cx| {
        editor.blocks.list.scroll_to(gpui::ListOffset {
            item_ix: 300,
            offset_in_item: gpui::px(0.),
        });
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_input("x");
    assert_eq!(
        texts(&editor, cx)[1],
        "xParagraph 0 with enough words to wrap a little"
    );
}

#[gpui::test]
fn focusing_an_offscreen_block_scrolls_it_into_view(cx: &mut TestAppContext) {
    let md = long_note(400);
    let (editor, cx, _) = setup(cx, &[md.as_str()]);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
    cx.run_until_parked();
    focus_block(&editor, cx, 350, 0);
    let visible = editor.read_with(cx, |editor, _| {
        let list = &editor.blocks.list;
        let viewport = list.viewport_bounds();
        list.bounds_for_item(350)
            .is_some_and(|b| b.bottom() > viewport.top() && b.top() < viewport.bottom())
    });
    assert!(visible, "the focused block is scrolled into view");
    cx.simulate_input("y");
    assert_eq!(
        texts(&editor, cx)[350],
        "yParagraph 349 with enough words to wrap a little"
    );
}

#[gpui::test]
fn an_issue_link_becomes_an_entity_with_facts_for_the_pill_and_the_ai(cx: &mut TestAppContext) {
    let (editor, cx, _) = setup(
        cx,
        &["# Tickets\nTickets pendientes por owner:\nhttps://github.com/acme/api/issues/3"],
    );
    editor.update_in(cx, |editor, window, cx| {
        editor.context.note = None;
        editor.sync_context(window, cx);
        let ctx = editor.context.note.as_ref().unwrap();
        let entity = ctx.entities[0].clone();
        assert_eq!(entity.key, "gh-issue:acme/api#3");
        assert!(editor.has_context_pills(ctx.block_ids[entity.block]));
        assert!(ctx.pr_refs().is_empty() && ctx.issue_refs().len() == 1);

        let note_id = ctx.note_id;
        let result = notes_context::FetchResult {
            issues: vec![notes_context::IssueFacts {
                repo: "acme/api".into(),
                number: 3,
                title: "Login fails".into(),
                url: "https://github.com/acme/api/issues/3".into(),
                is_open: true,
                state_reason: None,
                assignees: vec!["ana".into()],
                labels: vec![],
                source: notes_context::manifest::GITHUB_PR_GH.into(),
            }],
            ..Default::default()
        };
        editor.apply_fetch(note_id, result);
        assert!(editor.next_refresh_in_ms().is_some(), "issues stay fresh");
        let sidecar = editor.context_sidecar().unwrap();
        assert_eq!(sidecar["entities"][0]["facts"]["state"], "open");
        assert_eq!(sidecar["entities"][0]["facts"]["assignees"][0], "ana");
    });
}
