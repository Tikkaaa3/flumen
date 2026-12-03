//! Every Vim command, on a page built through `Library` as the editor
//! builds one, with Flumen's own edits and undo.

use std::ops::Range;

use flumen_model::{
    BlockKind, CodeLang, Document, Edit, Fragment, HeadingLevel, InsertBy, Layout, Library,
    MarkSet, Page as UiPage, Point, Selected, Selection, Snapshot, SpaceId, Timestamp, UiState,
};

use super::engine::{Host, Key, Mode, Vim};
use super::flat::Flat;
use crate::editor::motion::Dir;

struct Page {
    library: Library<Vec<Vec<flumen_model::Change>>>,
    space: SpaceId,
    selection: Option<Selection>,
    clipboard: Option<String>,
    now: i64,
    vim: Vim,
    /// The lines the screen shows, by number, for `H`, `M`, and `L`: the
    /// whole page when `None`.
    screen: Option<(usize, usize)>,
    /// How many lines a screen is, for `Ctrl+F` and `Ctrl+D`.
    screen_lines: usize,
    closed: bool,
}

impl Page {
    fn tick(&mut self) -> Timestamp {
        self.now += 5_000;
        Timestamp::from_millis(self.now)
    }
}

impl Host for Page {
    fn doc(&self) -> &Document {
        self.library.shown(self.space).unwrap()
    }

    fn blocks(&self) -> Range<usize> {
        0..self.doc().iter().len()
    }

    fn selection(&self) -> Option<Selection> {
        self.selection
    }

    fn set_selection(&mut self, selection: Selection, _: bool) {
        self.selection = Some(selection);
    }

    fn edit(&mut self, edit: Edit) -> bool {
        let Some(at) = self.selection else {
            return false;
        };
        let now = self.tick();
        match self.library.edit(self.space, at.into(), edit, now) {
            Some(Selected::Text(selection)) => {
                self.selection = Some(selection);
                true
            }
            Some(_) => true,
            None => false,
        }
    }

    fn undo(&mut self, held: bool) -> bool {
        let now = self.tick();
        let selected = match held {
            true => self.library.undo_held(self.space, now),
            false => self.library.undo(self.space, now),
        };
        self.step(selected)
    }

    fn redo(&mut self, held: bool) -> bool {
        let now = self.tick();
        let selected = match held {
            true => self.library.redo_held(self.space, now),
            false => self.library.redo(self.space, now),
        };
        self.step(selected)
    }

    /// Line by line as the editor's rows, and like its Up and Down, a
    /// step from the first or last line goes to that line's edge, which
    /// the host must not count as a row moved.
    fn rows(&mut self, dir: Dir, count: usize) -> usize {
        let flat = Flat::of(self.doc(), self.blocks());
        let mut head = flat.at(self.selection.unwrap().head).unwrap();
        let column = head - flat.line_start(head);
        let mut moved = 0;
        for _ in 0..count {
            let by = match dir {
                Dir::Back => -1,
                Dir::Forward => 1,
            };
            let line = flat.line_by(head, by);
            if line == flat.line_start(head) {
                // The app's edge jump: column 0 going up, the end going
                // down. The caret moves, but not to another row.
                head = match dir {
                    Dir::Back => line,
                    Dir::Forward => flat.line_end(line),
                };
                break;
            }
            head = flat.snap((line + column).min(flat.line_end(line)));
            moved += 1;
        }
        self.selection = Some(Selection::caret(flat.point(head)));
        moved
    }

    fn hold(&mut self) {
        self.library.hold_step(self.space);
    }

    fn release(&mut self) {
        self.library.release_step(self.space);
    }

    fn copy(&mut self, text: String) {
        self.clipboard = Some(text);
    }

    fn clipboard(&mut self) -> Option<String> {
        self.clipboard.clone()
    }

    fn pass(&mut self, key: Key) {
        self.type_key(key);
    }

    fn screen(&mut self) -> Option<(Point, Point)> {
        let flat = Flat::of(self.doc(), self.blocks());
        let (top, bottom) = self.screen.unwrap_or((0, flat.text.matches('\n').count()));
        Some((
            flat.point(flat.line_at(top)),
            flat.point(flat.line_at(bottom)),
        ))
    }

    fn page(&mut self, dir: Dir, half: bool) {
        let lines = match half {
            true => self.screen_lines / 2,
            false => self.screen_lines,
        };
        self.rows(dir, lines);
    }

    fn close(&mut self) {
        self.closed = true;
    }

    /// As the editor's: on the last line of a last block that isn't a
    /// paragraph, a new line after it.
    fn spare_line(&mut self) -> bool {
        let flat = Flat::of(self.doc(), self.blocks());
        let head = flat.at(self.selection.unwrap().head).unwrap();
        let Some((last, _)) = self.doc().iter().last() else {
            return false;
        };
        if last.kind() == BlockKind::Paragraph || flat.line_end(head) < flat.len() {
            return false;
        }
        let after = last.id();
        self.edit(Edit::AddEndLine { after })
    }
}

impl Page {
    fn step(&mut self, selected: Option<Selected>) -> bool {
        let Some(selected) = selected else {
            return false;
        };
        if let Selected::Text(selection) = selected {
            let doc = self.doc();
            let start = doc.start().unwrap();
            self.selection = Some(Selection {
                anchor: doc.clamp(selection.anchor).unwrap_or(start),
                head: doc.clamp(selection.head).unwrap_or(start),
            });
        }
        true
    }

    /// Presses `keys`. Keys Vim leaves to the app type, as the editor
    /// would: text, Enter, and Backspace.
    fn press(&mut self, keys: &str) -> &mut Self {
        for key in parse(keys) {
            let mut vim = std::mem::take(&mut self.vim);
            let took = vim.key(key, self);
            self.vim = vim;
            if !took {
                self.type_key(key);
            }
        }
        self
    }

    /// What the editor does with a key Vim left to it.
    fn type_key(&mut self, key: Key) {
        {
            let at = self.selection.unwrap();
            let range = self.doc().range(at.anchor, at.head).unwrap();
            let edit = match key {
                Key::Char(c) => Edit::Insert {
                    range,
                    text: c.to_string(),
                    marks: MarkSet::EMPTY,
                    by: InsertBy::Typing,
                },
                Key::Enter => Edit::Break { range },
                // `Tab` in a table goes to the next cell, as the editor's.
                Key::Tab => Edit::Table {
                    at: at.head,
                    op: flumen_model::TableOp::Next,
                },
                Key::Backspace if at.head.offset == 0 => Edit::BackspaceAtStart {
                    block: at.head.block,
                },
                Key::Backspace => {
                    let start = Point {
                        block: at.head.block,
                        offset: at.head.offset - 1,
                    };
                    Edit::Delete {
                        range: self.doc().range(start, at.head).unwrap(),
                        by: flumen_model::DeleteBy::Char,
                    }
                }
                _ => return,
            };
            // Typing joins its undo step as the editor's does.
            self.now -= 4_900;
            self.edit(edit);
        }
    }

    /// The page's lines with `|` at the cursor: Visual's own, else the
    /// caret.
    fn shown(&self) -> String {
        let flat = Flat::of(self.doc(), self.blocks());
        let cursor = self
            .vim
            .visual_cursor()
            .filter(|_| matches!(self.vim.mode, Mode::Visual { .. }))
            .unwrap_or(self.selection.unwrap().head);
        let at = flat.at(cursor).unwrap();
        format!("{}|{}", &flat.text[..at], &flat.text[at..])
    }

    fn kinds(&self) -> Vec<BlockKind> {
        self.doc().iter().map(|(block, _)| block.kind()).collect()
    }

    fn selected(&self) -> String {
        let at = self.selection.unwrap();
        let doc = self.doc();
        doc.text_in(doc.range(at.anchor, at.head).unwrap())
    }
}

fn parse(keys: &str) -> Vec<Key> {
    let mut out = vec![];
    let mut rest = keys;
    while let Some(c) = rest.chars().next() {
        let named = [
            ("<Esc>", Key::Esc),
            ("<CR>", Key::Enter),
            ("<BS>", Key::Backspace),
            ("<Del>", Key::Delete),
            ("<C-r>", Key::CtrlR),
            ("<C-d>", Key::CtrlD),
            ("<C-u>", Key::CtrlU),
            ("<C-f>", Key::CtrlF),
            ("<C-b>", Key::CtrlB),
            ("<C-v>", Key::CtrlV),
            ("<C-w>", Key::CtrlW),
            ("<Down>", Key::Down),
            ("<Up>", Key::Up),
            ("<Left>", Key::Left),
            ("<Right>", Key::Right),
            ("<Tab>", Key::Tab),
        ]
        .into_iter()
        .find(|(name, _)| rest.starts_with(name));
        match named {
            Some((name, key)) => {
                out.push(key);
                rest = &rest[name.len()..];
            }
            None => {
                out.push(Key::Char(c));
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// A page of blocks. `# ` starts a heading, `- ` a bulleted line, and
/// `code:` a code block, whose `\n`s are its own lines. `|` is the caret.
fn page(blocks: &[&str]) -> Page {
    let mut library = Library::open(
        Snapshot {
            spaces: vec![],
            ui: UiState::new(UiPage::Spaces, None),
            open_document: None,
            ..Snapshot::default()
        },
        Vec::<Vec<flumen_model::Change>>::new(),
        Timestamp::from_millis(0),
    );
    let space = library.create_space(Layout::Pages, Timestamp::from_millis(1));
    let mut page = Page {
        library,
        space,
        selection: None,
        clipboard: None,
        now: 1_000,
        vim: Vim::default(),
        screen: None,
        screen_lines: 4,
        closed: false,
    };
    let mut caret = None;
    for (n, spec) in blocks.iter().enumerate() {
        let (kind, text) = if let Some(text) = spec.strip_prefix("# ") {
            (BlockKind::Heading(HeadingLevel::One), text)
        } else if let Some(text) = spec.strip_prefix("- ") {
            (BlockKind::Bulleted, text)
        } else if let Some(text) = spec.strip_prefix("code:") {
            (BlockKind::Code(CodeLang::Plain), text)
        } else if let Some(text) = spec.strip_prefix("table:") {
            // A paste of tab-separated lines makes the table.
            (BlockKind::Paragraph, text)
        } else if let Some(text) = spec.strip_prefix("callout:") {
            (
                BlockKind::Callout(flumen_model::Callout::of_type("note", false)),
                text,
            )
        } else {
            (BlockKind::Paragraph, *spec)
        };
        let marker = text.find('|');
        let text = text.replace('|', "");
        let last = page.doc().get(page.doc().iter().len() - 1).unwrap().id();
        page.selection = Some(Selection::caret(Point {
            block: last,
            offset: 0,
        }));
        if n > 0 {
            page.edit(Edit::PutLines {
                at: last,
                below: true,
                lines: Fragment::blank(kind, 0),
            });
        } else if kind != BlockKind::Paragraph {
            let range = page
                .doc()
                .range(page.selection.unwrap().head, page.selection.unwrap().head)
                .unwrap();
            page.edit(Edit::SetKind { range, kind });
        }
        let id = page.selection.unwrap().head.block;
        let at = Point {
            block: id,
            offset: 0,
        };
        let range = page.doc().range(at, at).unwrap();
        // A callout keeps its lines only from a paste of lines.
        let table = spec.starts_with("table:");
        page.edit(match kind.is_callout() {
            _ if table => Edit::Insert {
                range,
                text: text.clone(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
            true => Edit::PasteFragment {
                range,
                fragment: Fragment::plain(&text),
            },
            false => Edit::Insert {
                range,
                text: text.clone(),
                marks: MarkSet::EMPTY,
                by: InsertBy::Paste,
            },
        });
        let made = page.doc().block(id).unwrap().kind();
        match table {
            true => assert!(made.is_table(), "{spec}"),
            false => assert_eq!(made, kind, "{spec}"),
        }
        if let Some(offset) = marker {
            caret = Some(Point {
                block: id,
                offset: offset as u32,
            });
        }
    }
    let start = page.doc().start().unwrap();
    page.selection = Some(Selection::caret(caret.unwrap_or(start)));
    page
}

fn after(blocks: &[&str], keys: &str) -> String {
    page(blocks).press(keys).shown()
}

// Motions.

#[test]
fn h_and_l_move_by_a_character_and_stay_on_the_line() {
    assert_eq!(after(&["ab|cd", "ef"], "h"), "a|bcd\nef");
    assert_eq!(after(&["ab|cd", "ef"], "hhh"), "|abcd\nef");
    assert_eq!(after(&["ab|cd", "ef"], "l"), "abc|d\nef");
    // Normal's caret stays on the last character.
    assert_eq!(after(&["ab|cd", "ef"], "llll"), "abc|d\nef");
    assert_eq!(after(&["ab|cd"], "3h"), "|abcd");
    assert_eq!(after(&["ab|cd"], " "), "abc|d");
    assert_eq!(after(&["ab|cd"], "<BS>"), "a|bcd");
}

#[test]
fn j_and_k_move_by_a_line_and_keep_the_caret_on_a_character() {
    assert_eq!(after(&["ab|cd", "efgh"], "j"), "abcd\nef|gh");
    assert_eq!(after(&["abcd", "ef|gh"], "k"), "ab|cd\nefgh");
    assert_eq!(after(&["abc|d", "ef"], "j"), "abcd\ne|f");
    assert_eq!(after(&["|a", "b", "c", "d"], "3j"), "a\nb\nc\n|d");
    assert_eq!(after(&["|a", "b"], "<CR>"), "a\n|b");
}

#[test]
fn word_motions_stop_where_vim_stops() {
    let line = ["|foo.bar baz  qux"];
    assert_eq!(after(&line, "w"), "foo|.bar baz  qux");
    assert_eq!(after(&line, "ww"), "foo.|bar baz  qux");
    assert_eq!(after(&line, "W"), "foo.bar |baz  qux");
    assert_eq!(after(&line, "3w"), "foo.bar |baz  qux");
    assert_eq!(after(&line, "e"), "fo|o.bar baz  qux");
    assert_eq!(after(&line, "E"), "foo.ba|r baz  qux");
    assert_eq!(after(&["foo.bar baz  qu|x"], "b"), "foo.bar baz  |qux");
    assert_eq!(after(&["foo.bar baz  qu|x"], "bb"), "foo.bar |baz  qux");
    assert_eq!(after(&["foo.bar baz|"], "B"), "foo.bar |baz");
    assert_eq!(after(&["foo.bar |baz"], "B"), "|foo.bar baz");
    // Across lines, and an empty line is a word of its own.
    assert_eq!(after(&["one tw|o", "", "three"], "w"), "one two\n|\nthree");
    assert_eq!(after(&["one tw|o", "", "three"], "ww"), "one two\n\n|three");
    assert_eq!(after(&["one", "|three"], "b"), "|one\nthree");
    assert_eq!(after(&["on|e", "three"], "e"), "one\nthre|e");
}

#[test]
fn line_motions_go_to_its_start_first_letter_and_end() {
    assert_eq!(after(&["  ab c|d"], "0"), "|  ab cd");
    assert_eq!(after(&["  ab c|d"], "^"), "  |ab cd");
    assert_eq!(after(&["|  abcd"], "$"), "  abc|d");
    assert_eq!(after(&["|ab", "cd"], "2$"), "ab\nc|d");
}

#[test]
fn gg_and_g_go_to_the_first_and_last_line_or_line_n() {
    assert_eq!(after(&["a", "b", "  |c"], "gg"), "|a\nb\n  c");
    assert_eq!(after(&["|a", "b", "  c"], "G"), "a\nb\n  |c");
    assert_eq!(after(&["|a", "b", "c"], "2G"), "a\n|b\nc");
    assert_eq!(after(&["a", "b", "|c"], "2gg"), "a\n|b\nc");
}

#[test]
fn braces_go_to_the_blank_line_around_a_paragraph() {
    let lines = ["|a", "b", "", "c", "d", "", "e"];
    assert_eq!(after(&lines, "}"), "a\nb\n|\nc\nd\n\ne");
    assert_eq!(after(&lines, "}}"), "a\nb\n\nc\nd\n|\ne");
    assert_eq!(after(&lines, "3}"), "a\nb\n\nc\nd\n\n|e");
    assert_eq!(after(&["a", "", "b", "|c"], "{"), "a\n|\nb\nc");
    assert_eq!(after(&["a", "", "b", "|c"], "{{"), "|a\n\nb\nc");
}

#[test]
fn f_t_and_their_repeats_find_on_the_line() {
    let line = ["|a,b,c,d"];
    assert_eq!(after(&line, "f,"), "a|,b,c,d");
    assert_eq!(after(&line, "2f,"), "a,b|,c,d");
    assert_eq!(after(&line, "t,"), "|a,b,c,d");
    assert_eq!(after(&line, "tc"), "a,b|,c,d");
    assert_eq!(after(&line, "f,;"), "a,b|,c,d");
    assert_eq!(after(&line, "f,;;,"), "a,b|,c,d");
    assert_eq!(after(&line, "t,;"), "a,|b,c,d");
    assert_eq!(after(&["a,b,c,|d"], "F,"), "a,b,c|,d");
    assert_eq!(after(&["a,b,c,|d"], "T,"), "a,b,c,|d");
    assert_eq!(after(&["a,b,c,|d"], "Tb"), "a,b|,c,d");
    assert_eq!(after(&["a,b,c,|d"], "F,;"), "a,b|,c,d");
    // Nothing to find stays put, and the next line isn't looked in.
    assert_eq!(after(&["|ab", "x"], "fx"), "|ab\nx");
}

// Edits.

#[test]
fn i_a_i_and_a_start_insert_where_vim_does() {
    // Esc leaves the caret on the last character typed.
    assert_eq!(after(&["ab|cd"], "iX<Esc>"), "ab|Xcd");
    assert_eq!(after(&["ab|cd"], "aX<Esc>"), "abc|Xd");
    assert_eq!(after(&["  ab|cd"], "IX<Esc>"), "  |Xabcd");
    assert_eq!(after(&["ab|cd"], "AX<Esc>"), "abcd|X");
    let mut page = page(&["ab|cd"]);
    page.press("i");
    assert_eq!(page.vim.mode, Mode::Insert);
    page.press("<Esc>");
    assert_eq!(page.vim.mode, Mode::Normal);
    assert_eq!(page.shown(), "a|bcd", "Esc steps back a character");
}

#[test]
fn o_and_capital_o_open_a_line_below_and_above() {
    assert_eq!(after(&["a|b", "c"], "oX<Esc>"), "ab\n|X\nc");
    assert_eq!(after(&["a", "b|c"], "OX<Esc>"), "a\n|X\nbc");
    // A list line opens a list line.
    let mut list = page(&["- on|e"]);
    list.press("otwo<Esc>");
    assert_eq!(list.shown(), "one\ntw|o");
    assert_eq!(list.kinds(), vec![BlockKind::Bulleted, BlockKind::Bulleted]);
}

#[test]
fn x_deletes_characters_into_the_clipboard() {
    let mut page = page(&["ab|cd"]);
    page.press("x");
    assert_eq!(page.shown(), "ab|d");
    assert_eq!(page.clipboard.as_deref(), Some("c"));
    assert_eq!(after(&["ab|cd"], "5x"), "a|b");
    assert_eq!(after(&["ab|cd"], "<Del>"), "ab|d");
}

#[test]
fn dd_yy_and_cc_take_whole_lines() {
    let mut dd = page(&["a", "b|b", "c"]);
    dd.press("dd");
    assert_eq!(dd.shown(), "a\n|c");
    assert_eq!(dd.clipboard.as_deref(), Some("bb\n"));
    assert_eq!(after(&["a", "|b", "c", "d"], "2dd"), "a\n|d");
    assert_eq!(after(&["a", "|b"], "dd"), "|a");
    assert_eq!(after(&["|a"], "dd"), "|");
    let mut yy = page(&["a|b", "c"]);
    yy.press("yy");
    assert_eq!(yy.clipboard.as_deref(), Some("ab\n"));
    assert_eq!(yy.shown(), "a|b\nc");
    assert_eq!(after(&["a", "b|b", "c"], "ccX<Esc>"), "a\n|X\nc");
}

#[test]
fn dd_keeps_the_kinds_of_the_lines_left() {
    let mut page = page(&["# Title|", "body", "- item"]);
    page.press("dd");
    assert_eq!(page.shown(), "|body\nitem");
    assert_eq!(
        page.kinds(),
        vec![BlockKind::Paragraph, BlockKind::Bulleted]
    );
    let mut page = self::page(&["# Title", "bo|dy", "- item"]);
    page.press("dd");
    assert_eq!(
        page.kinds(),
        vec![BlockKind::Heading(HeadingLevel::One), BlockKind::Bulleted]
    );
}

#[test]
fn p_and_capital_p_put_characters_and_lines() {
    assert_eq!(after(&["a|bc"], "xp"), "ac|b");
    assert_eq!(after(&["a|bc"], "xP"), "a|bc");
    assert_eq!(after(&["|ab", "cd"], "yyjp"), "ab\ncd\n|ab");
    assert_eq!(after(&["|ab", "cd"], "yyjP"), "ab\n|ab\ncd");
    assert_eq!(after(&["|ab", "cd"], "ddp"), "cd\n|ab");
    assert_eq!(after(&["a|b"], "yl3p"), "abbb|b");
}

#[test]
fn a_put_line_keeps_its_kind() {
    let mut page = page(&["# Head|ing", "text"]);
    page.press("yyjp");
    assert_eq!(page.shown(), "Heading\ntext\n|Heading");
    assert_eq!(
        page.kinds(),
        vec![
            BlockKind::Heading(HeadingLevel::One),
            BlockKind::Paragraph,
            BlockKind::Heading(HeadingLevel::One)
        ]
    );
}

#[test]
fn text_from_another_app_puts_as_characters_or_as_lines() {
    let mut page = page(&["a|b"]);
    page.clipboard = Some("XY".into());
    page.press("p");
    assert_eq!(page.shown(), "abX|Y");
    let mut page = self::page(&["a|b", "c"]);
    page.clipboard = Some("one\r\ntwo\r\n".into());
    page.press("p");
    assert_eq!(page.shown(), "ab\n|one\ntwo\nc");
}

#[test]
fn j_joins_lines_with_one_space() {
    assert_eq!(after(&["a|b", "   cd"], "J"), "ab| cd");
    assert_eq!(after(&["|a", "b", "c"], "3J"), "a b| c");
    assert_eq!(after(&["|a ", "b"], "J"), "a |b");
    assert_eq!(after(&["|a", "", "b"], "J"), "|a\nb");
}

#[test]
fn r_and_tilde_change_characters_in_place() {
    assert_eq!(after(&["a|bcd"], "rx"), "a|xcd");
    assert_eq!(after(&["a|bcd"], "3rx"), "axx|x");
    assert_eq!(after(&["a|bcd"], "9rx"), "a|bcd");
    assert_eq!(after(&["|aBc"], "~"), "A|Bc");
    assert_eq!(after(&["|aBc"], "3~"), "Ab|C");
}

#[test]
fn u_and_ctrl_r_undo_and_redo_through_flumens_history() {
    let mut page = page(&["a|bc"]);
    page.press("x");
    assert_eq!(page.shown(), "a|c");
    page.press("u");
    assert_eq!(page.shown(), "a|bc");
    page.press("<C-r>");
    assert_eq!(page.shown(), "a|c");
    let mut page = self::page(&["|abc"]);
    page.press("xxxuu");
    assert_eq!(page.shown(), "|bc");
}

#[test]
fn a_change_and_the_text_typed_after_it_are_one_undo_step() {
    let mut page = page(&["|one two"]);
    page.press("cwthree four<Esc>");
    assert_eq!(page.shown(), "three fou|r two");
    page.press("u");
    assert_eq!(page.shown(), "|one two");
    let mut page = self::page(&["a|b", "c"]);
    page.press("2ddu");
    assert_eq!(page.shown(), "a|b\nc");
}

// Operators, counts, and text objects.

#[test]
fn operators_take_any_motion() {
    assert_eq!(after(&["|one two three"], "dw"), "|two three");
    assert_eq!(after(&["|one two three"], "d2w"), "|three");
    assert_eq!(after(&["|one two three"], "2dw"), "|three");
    assert_eq!(after(&["|one two three"], "d3w"), "|");
    assert_eq!(after(&["one |two three"], "d$"), "one| ");
    assert_eq!(after(&["one |two three"], "D"), "one| ");
    assert_eq!(after(&["one two |three"], "d0"), "|three");
    assert_eq!(after(&["one two |three"], "db"), "one |three");
    assert_eq!(after(&["|one two three"], "de"), "| two three");
    assert_eq!(after(&["|a,b,c"], "df,"), "|b,c");
    assert_eq!(after(&["|a,b,c"], "dt,"), "|,b,c");
    assert_eq!(after(&["a", "|b", "c", "d"], "dj"), "a\n|d");
    assert_eq!(after(&["a", "b", "|c", "d"], "dk"), "a\n|d");
    assert_eq!(after(&["a", "|b", "c", "d"], "dG"), "|a");
    assert_eq!(after(&["a", "b", "|c", "d"], "dgg"), "|d");
    assert_eq!(after(&["a", "|b", "c"], "cGX<Esc>"), "a\n|X");
    assert_eq!(after(&["|one two"], "cwX<Esc>"), "|X two");
    assert_eq!(after(&["one |two"], "C!<Esc>"), "one |!");
    assert_eq!(after(&["|ab", "cd"], "yjjp"), "ab\ncd\n|ab\ncd");
    assert_eq!(after(&["one |two"], "ywP"), "one tw|otwo");
}

#[test]
fn dw_on_a_lines_last_word_stops_at_its_end() {
    assert_eq!(after(&["one |two", "three"], "dw"), "one| \nthree");
    assert_eq!(after(&["a |b", "", "c"], "dw"), "a| \n\nc");
}

#[test]
fn d_brace_from_a_lines_start_takes_whole_lines() {
    assert_eq!(after(&["|a", "b", "", "c"], "d}"), "|\nc");
    assert_eq!(after(&["a|b", "c", "", "d"], "d}"), "|a\n\nd");
}

#[test]
fn counts_move_and_repeat() {
    assert_eq!(after(&["|a", "b", "c", "d", "e"], "3j"), "a\nb\nc\n|d\ne");
    assert_eq!(after(&["|a", "b", "c", "d", "e"], "2d2d"), "|e");
    assert_eq!(after(&["|a b c d e"], "2d2w"), "|e");
    assert_eq!(after(&["|a", "b", "c"], "10j"), "a\nb\n|c");
}

#[test]
fn word_objects_take_a_word_and_its_spaces() {
    assert_eq!(after(&["one t|wo three"], "diw"), "one | three");
    assert_eq!(after(&["one t|wo three"], "daw"), "one |three");
    assert_eq!(after(&["one two t|hree"], "daw"), "one tw|o");
    assert_eq!(after(&["one t|wo three"], "ciwX<Esc>"), "one |X three");
    assert_eq!(after(&["a foo.b|ar c"], "diW"), "a | c");
}

#[test]
fn quote_objects_take_the_quoted_text() {
    assert_eq!(after(&["say \"he|llo\" now"], "di\""), "say \"|\" now");
    assert_eq!(after(&["say \"he|llo\" now"], "da\""), "say |now");
    assert_eq!(
        after(&["|say \"hello\" now"], "ci\"X<Esc>"),
        "say \"|X\" now"
    );
    assert_eq!(after(&["it's 'o|k'"], "di'"), "it's '|'");
    assert_eq!(
        after(&["say \"a\" and \"|b\""], "di\""),
        "say \"a\" and \"|\""
    );
}

#[test]
fn paren_objects_take_the_brackets_text() {
    assert_eq!(after(&["f(a, (b|), c)"], "di("), "f(a, (|), c)");
    assert_eq!(after(&["f(a, (b), |c)"], "di("), "f(|)");
    assert_eq!(after(&["f(a, (b|), c)"], "da("), "f(a, |, c)");
    assert_eq!(after(&["f(a, |b)"], "dib"), "f(|)");
    assert_eq!(after(&["f|(a)"], "ci)X<Esc>"), "f(|X)");
}

#[test]
fn paragraph_objects_take_its_lines() {
    let lines = ["a", "", "b", "|c", "", "", "d"];
    assert_eq!(after(&lines, "dip"), "a\n\n|\n\nd");
    assert_eq!(after(&lines, "dap"), "a\n\n|d");
    let mut page = page(&lines);
    page.press("yip");
    assert_eq!(page.clipboard.as_deref(), Some("b\nc\n"));
}

#[test]
fn dot_repeats_the_last_change() {
    assert_eq!(after(&["|a b c d"], "dw.."), "|d");
    assert_eq!(after(&["|a", "b", "c", "d"], "dd."), "|c\nd");
    assert_eq!(after(&["|abcdef"], "x3."), "|ef");
    assert_eq!(
        after(&["|one two", "three four"], "cwX<Esc>w."),
        "X |X\nthree four"
    );
    assert_eq!(after(&["|a", "b"], "AX<Esc>j."), "aX\nb|X");
    assert_eq!(after(&["|a", "b"], "oX<Esc>."), "a\nX\n|X\nb");
    assert_eq!(after(&["|aaa"], "rb.l."), "b|ba");
    // Moves and yanks aren't changes.
    assert_eq!(after(&["|a b c d"], "dwwyw."), "b |d");
}

// Visual.

#[test]
fn visual_selects_characters_and_lines() {
    let mut page = page(&["a|bcd", "ef"]);
    page.press("vl");
    assert_eq!(page.vim.mode, Mode::Visual { line: false });
    assert_eq!(page.selected(), "bc");
    page.press("d");
    assert_eq!(page.shown(), "a|d\nef");
    assert_eq!(page.clipboard.as_deref(), Some("bc"));
    assert_eq!(page.vim.mode, Mode::Normal);
    let mut lines = self::page(&["a", "|b", "c", "d"]);
    lines.press("Vj");
    assert_eq!(lines.selected(), "b\nc");
    lines.press("d");
    assert_eq!(lines.shown(), "a\n|d");
    assert_eq!(after(&["a|bcd"], "vly$p"), "abcdb|c");
    assert_eq!(after(&["|ab", "cd"], "Vjy"), "|ab\ncd");
}

#[test]
fn visual_takes_motions_objects_and_changes() {
    assert_eq!(after(&["one t|wo three"], "viwd"), "one | three");
    assert_eq!(after(&["|one two"], "vecchat<Esc>"), "cha|t two");
    assert_eq!(after(&["|one two"], "vecX<Esc>"), "|X two");
    assert_eq!(after(&["one |two"], "vbd"), "|wo");
    assert_eq!(after(&["a|bcd"], "vllohd"), "|");
    assert_eq!(after(&["|ab", "cd"], "vjx"), "|d");
}

#[test]
fn esc_leaves_visual_and_normal_leaves_esc_to_the_app() {
    let mut page = page(&["a|bcd"]);
    page.press("vl<Esc>");
    assert_eq!(page.vim.mode, Mode::Normal);
    assert_eq!(page.shown(), "ab|cd");
    assert!(page.selection.unwrap().is_caret());
    let mut vim = std::mem::take(&mut page.vim);
    assert!(!vim.key(Key::Esc, &mut page), "Esc in Normal is the app's");
    // A pending command takes it, and drops the command.
    vim.key(Key::Char('d'), &mut page);
    assert!(vim.key(Key::Esc, &mut page));
    page.vim = vim;
    page.press("x");
    assert_eq!(page.shown(), "ab|d");
}

#[test]
fn a_dragged_selection_starts_visual() {
    let mut page = page(&["abcd"]);
    let doc = page.doc();
    let block = doc.get(0).unwrap().id();
    page.selection = Some(Selection {
        anchor: Point { block, offset: 1 },
        head: Point { block, offset: 3 },
    });
    page.press("d");
    assert_eq!(page.shown(), "a|d");
}

// Code blocks.

#[test]
fn a_code_blocks_own_lines_take_the_line_keys() {
    let mut page = page(&["intro", "code:let a = 1;\nlet |b = 2;\nlet c = 3;", "outro"]);
    page.press("dd");
    assert_eq!(page.shown(), "intro\nlet a = 1;\n|let c = 3;\noutro");
    assert_eq!(
        page.kinds(),
        vec![
            BlockKind::Paragraph,
            BlockKind::Code(CodeLang::Plain),
            BlockKind::Paragraph
        ]
    );
    page.press("p");
    assert_eq!(
        page.shown(),
        "intro\nlet a = 1;\nlet c = 3;\n|let b = 2;\noutro"
    );
    page.press("kOx<Esc>");
    assert_eq!(
        page.shown(),
        "intro\nlet a = 1;\n|x\nlet c = 3;\nlet b = 2;\noutro"
    );
    assert_eq!(
        page.doc().iter().len(),
        3,
        "the code block's lines stay in it"
    );
    page.press("jjj");
    assert_eq!(
        page.shown(),
        "intro\nlet a = 1;\nx\nlet c = 3;\nlet b = 2;\n|outro"
    );
}

#[test]
fn a_page_with_every_line_deleted_keeps_one() {
    let mut page = page(&["|a", "b"]);
    page.press("dGiX<Esc>");
    assert_eq!(page.shown(), "|X");
    page.press("uu");
    assert_eq!(page.shown(), "|a\nb");
}

// More of Vim's essentials.

#[test]
fn s_capital_s_x_and_y_are_vims_short_forms() {
    assert_eq!(after(&["a|bcd"], "sX<Esc>"), "a|Xcd");
    assert_eq!(after(&["a|bcd"], "2sX<Esc>"), "a|Xd");
    assert_eq!(after(&["|", "b"], "sX<Esc>"), "|X\nb");
    assert_eq!(after(&["a", "  b|c", "d"], "SX<Esc>"), "a\n|X\nd");
    assert_eq!(after(&["ab|cd"], "X"), "a|cd");
    assert_eq!(after(&["ab|cd"], "5X"), "|cd");
    let mut page = page(&["a|b", "c"]);
    page.press("Y");
    assert_eq!(page.clipboard.as_deref(), Some("ab\n"));
    assert_eq!(after(&["a|bc", "def"], "sX<Esc>j."), "aXc\nd|Xf");
}

#[test]
fn capital_r_writes_over_and_backspace_gives_it_back() {
    assert_eq!(after(&["a|bcd"], "RXY<Esc>"), "aX|Yd");
    assert_eq!(after(&["a|b"], "RXYZ<Esc>"), "aXY|Z");
    assert_eq!(after(&["a|bcd"], "RXY<BS><Esc>"), "a|Xcd");
    let mut page = page(&["a|bcd"]);
    page.press("R");
    assert_eq!(page.vim.mode, Mode::Replace);
    page.press("X<Esc>");
    assert_eq!(page.vim.mode, Mode::Normal);
    page.press("u");
    assert_eq!(page.shown(), "a|bcd");
    assert_eq!(after(&["|abcd"], "RXY<Esc>l."), "XYX|Y");
}

#[test]
fn line_motions_plus_minus_underscore_and_g_underscore() {
    assert_eq!(after(&["|a", "  b"], "+"), "a\n  |b");
    assert_eq!(after(&["  a", "|b"], "-"), "  |a\nb");
    assert_eq!(after(&["a|bc  "], "g_"), "ab|c  ");
    assert_eq!(after(&["a", "|b", "c"], "d_"), "a\n|c");
    assert_eq!(after(&["a", "|b", "c"], "d+"), "|a");
}

#[test]
fn ge_goes_back_to_the_end_of_a_word() {
    assert_eq!(after(&["one two thr|ee"], "ge"), "one tw|o three");
    assert_eq!(after(&["one two.thr|ee"], "ge"), "one two|.three");
    assert_eq!(after(&["one two.thr|ee"], "gE"), "on|e two.three");
    assert_eq!(after(&["one", "tw|o"], "ge"), "on|e\ntwo");
    assert_eq!(after(&["one two thr|ee"], "dge"), "one tw|e");
}

#[test]
fn percent_jumps_to_the_matching_bracket() {
    assert_eq!(after(&["|f(a[b]{c})"], "%"), "f(a[b]{c}|)");
    assert_eq!(after(&["f(a[b]{c}|)"], "%"), "f|(a[b]{c})");
    assert_eq!(after(&["f(a|[b]{c})"], "%"), "f(a[b|]{c})");
    assert_eq!(after(&["|f(a)", "b"], "d%"), "|\nb");
    assert_eq!(after(&["code:|{\n  a\n}"], "%"), "{\n  a\n|}");
    assert_eq!(
        after(&["code:{\n  |a\n}"], "%"),
        "{\n  |a\n}",
        "only forward on the line"
    );
}

#[test]
fn slash_and_question_search_and_n_repeats() {
    let lines = ["|one two", "three two", "four"];
    assert_eq!(after(&lines, "/two<CR>"), "one |two\nthree two\nfour");
    assert_eq!(after(&lines, "/two<CR>n"), "one two\nthree |two\nfour");
    assert_eq!(after(&lines, "/two<CR>nn"), "one |two\nthree two\nfour");
    assert_eq!(after(&lines, "/two<CR>N"), "one two\nthree |two\nfour");
    assert_eq!(after(&lines, "G?two<CR>"), "one two\nthree |two\nfour");
    assert_eq!(after(&lines, "/TWO<CR>"), "|one two\nthree two\nfour");
    assert_eq!(after(&["|One one"], "/one<CR>"), "One |one");
    assert_eq!(after(&["|a One"], "/One<CR>"), "a |One");
    assert_eq!(after(&lines, "d/thr<CR>"), "|three two\nfour");
    assert_eq!(after(&lines, "/tx<BS>wo<CR>"), "one |two\nthree two\nfour");
    assert_eq!(after(&lines, "/two<Esc>"), "|one two\nthree two\nfour");
    let mut page = page(&lines);
    page.press("/tw");
    assert_eq!(page.vim.typed(), "/tw", "the foot shows the search");
}

#[test]
fn star_and_hash_find_the_word_under_the_cursor() {
    let lines = ["|two twofold", "x two"];
    assert_eq!(after(&lines, "*"), "two twofold\nx |two");
    assert_eq!(after(&lines, "*n"), "|two twofold\nx two");
    assert_eq!(after(&["two", "x |two"], "#"), "|two\nx two");
}

#[test]
fn indent_moves_list_lines_and_code_lines() {
    let mut list = page(&["- a", "- |b", "- c"]);
    list.press(">>");
    assert_eq!(list.doc().get(1).unwrap().depth(), 1);
    list.press("<<");
    assert_eq!(list.doc().get(1).unwrap().depth(), 0);
    list.press("gg>j");
    assert_eq!(list.doc().get(0).unwrap().depth(), 1);
    assert_eq!(list.doc().get(1).unwrap().depth(), 1);
    assert_eq!(list.doc().get(2).unwrap().depth(), 0);
    let mut code = page(&["code:|a\nb"]);
    code.press("2>>");
    assert_eq!(code.shown(), "    |a\n    b");
    code.press("<<");
    assert_eq!(code.shown(), "|a\n    b");
    code.press("j.");
    assert_eq!(code.shown(), "a\n|b");
}

#[test]
fn case_operators_change_case_by_motion_or_line() {
    assert_eq!(after(&["|one two"], "gUiw"), "|ONE two");
    assert_eq!(after(&["|ONE two"], "guw"), "|one two");
    assert_eq!(after(&["|One two"], "g~~"), "|oNE TWO");
    assert_eq!(after(&["a|b", "cd"], "gUU"), "|AB\ncd");
    assert_eq!(after(&["a|b", "cd"], "gUgU"), "|AB\ncd");
    assert_eq!(after(&["|ab", "cd"], "gUj"), "|AB\nCD");
    assert_eq!(after(&["|one two"], "gUiww."), "ONE |TWO");
}

#[test]
fn more_text_objects_take_brackets_of_every_kind() {
    assert_eq!(after(&["a[b|c]d"], "di["), "a[|]d");
    assert_eq!(after(&["a{b|c}d"], "da{"), "a|d");
    assert_eq!(after(&["a<b|c>d"], "ci<X<Esc>"), "a<|X>d");
    assert_eq!(after(&["code:f {\n  a|b\n}"], "diB"), "f {|}");
}

#[test]
fn visual_c_and_s_change_the_selection() {
    assert_eq!(after(&["a|bcd"], "vlcX<Esc>"), "a|Xd");
    assert_eq!(after(&["a|bcd"], "vlsX<Esc>"), "a|Xd");
    assert_eq!(after(&["a", "|b", "c", "d"], "VjcX<Esc>"), "a\n|X\nd");
    assert_eq!(after(&["a", "b|b", "c"], "vSX<Esc>"), "a\n|X\nc");
    assert_eq!(after(&["a", "b|b", "c"], "vCX<Esc>"), "a\n|X\nc");
}

#[test]
fn visual_line_keys_take_whole_lines() {
    assert_eq!(after(&["a", "b|b", "c"], "vD"), "a\n|c");
    assert_eq!(after(&["a", "b|b", "c"], "vX"), "a\n|c");
    let mut page = page(&["a", "b|b", "c"]);
    page.press("vY");
    assert_eq!(page.clipboard.as_deref(), Some("bb\n"));
}

#[test]
fn visual_case_join_and_replace() {
    assert_eq!(after(&["|abc"], "vl~"), "|ABc");
    assert_eq!(after(&["|ABC"], "vlu"), "|abC");
    assert_eq!(after(&["|abc"], "vlU"), "|ABc");
    assert_eq!(after(&["|a", "b", "c"], "VjjJ"), "a b| c");
    assert_eq!(after(&["|a", "  b"], "VjgJ"), "a|  b");
    assert_eq!(after(&["a|bcd"], "vlrx"), "a|xxd");
    assert_eq!(after(&["|ab", "cd"], "Vjrx"), "|xx\nxx");
}

#[test]
fn visual_put_replaces_the_selection() {
    let mut page = page(&["|one two"]);
    page.press("yiwwviwp");
    assert_eq!(page.shown(), "one on|e");
    assert_eq!(
        page.clipboard.as_deref(),
        Some("two"),
        "p keeps what it replaced"
    );
    let mut page = self::page(&["|one two"]);
    page.press("yiwwviwP");
    assert_eq!(page.clipboard.as_deref(), Some("one"), "P keeps the yank");
    assert_eq!(after(&["|a", "b", "c"], "yyjVp"), "a\n|a\nc");
}

#[test]
fn visual_indent_and_gv() {
    let mut list = page(&["- |a", "- b"]);
    list.press("Vj>");
    assert_eq!(list.doc().get(0).unwrap().depth(), 1);
    assert_eq!(list.doc().get(1).unwrap().depth(), 1);
    let mut page = self::page(&["a|bcd"]);
    page.press("vl<Esc>gv");
    assert_eq!(page.vim.mode, Mode::Visual { line: false });
    assert_eq!(page.selected(), "bc");
}

#[test]
fn dot_repeats_a_visual_change_on_as_much_text() {
    assert_eq!(after(&["|abcdef"], "vlx."), "|ef");
    assert_eq!(after(&["|a", "b", "c", "d", "e"], "Vjd."), "|e");
    assert_eq!(after(&["|abcd", "efgh"], "vlcX<Esc>j0."), "Xcd\n|Xgh");
}

#[test]
fn o_and_capital_o_open_lines_inside_a_callout() {
    let mut page = page(&["a", "callout:Title\nbo|dy", "z"]);
    page.press("Onew<Esc>");
    assert_eq!(page.shown(), "a\nTitle\nne|w\nbody\nz");
    assert_eq!(page.doc().iter().len(), 3, "the line is the callout's own");
    page.press("jolast<Esc>");
    assert_eq!(page.shown(), "a\nTitle\nnew\nbody\nlas|t\nz");
    assert_eq!(page.doc().iter().len(), 3);
    // Above a callout's title the line goes above the callout.
    page.press("ggjOtop<Esc>");
    assert_eq!(page.shown(), "a\nto|p\nTitle\nnew\nbody\nlast\nz");
    assert_eq!(page.doc().iter().len(), 4);
}

#[test]
fn capital_o_opens_a_line_above_wherever_the_caret_is() {
    for (blocks, want) in [
        (vec!["a", "b|c"], "a\n|X\nbc"),
        (vec!["|a"], "|X\na"),
        (vec!["# |h", "b"], "|X\nh\nb"),
        (vec!["a", "- |b"], "a\n|X\nb"),
        (vec!["a", "code:|x\ny"], "a\n|X\nx\ny"),
        (vec!["a", "code:x\n|y"], "a\nx\n|X\ny"),
    ] {
        let mut page = page(&blocks);
        page.press("OX<Esc>");
        assert_eq!(page.shown(), want, "{blocks:?}");
    }
}

#[test]
fn cw_on_a_one_character_word_changes_only_it() {
    assert_eq!(after(&["a |(beta) c"], "cwX<Esc>"), "a |Xbeta) c");
    assert_eq!(after(&["|a b c"], "cwX<Esc>"), "|X b c");
    assert_eq!(after(&["|one two three"], "c2wX<Esc>"), "|X three");
}

#[test]
fn indent_gives_a_line_that_is_no_list_a_tab() {
    assert_eq!(after(&["|one", "two"], ">>"), "\t|one\ntwo");
    assert_eq!(after(&["|one", "two"], ">j"), "\t|one\n\ttwo");
    assert_eq!(after(&["|one"], ">><<"), "|one");
    assert_eq!(after(&["  |one"], "<<"), "|one");
    let mut heading = page(&["# |Head"]);
    heading.press(">>");
    assert_eq!(heading.shown(), "\t|Head");
}

#[test]
fn a_motion_reads_the_page_once_until_it_changes() {
    let mut page = page(&["|abc", "def"]);
    page.press("l");
    let first = page.vim.flat_for_tests(&page);
    page.press("l");
    assert!(std::rc::Rc::ptr_eq(&first, &page.vim.flat_for_tests(&page)));
    page.press("x");
    assert!(!std::rc::Rc::ptr_eq(
        &first,
        &page.vim.flat_for_tests(&page)
    ));
}

#[test]
fn a_caret_left_past_a_lines_end_sits_on_its_last_character() {
    // As a click past the end of a line leaves it.
    assert_eq!(after(&["abc|"], "l"), "ab|c");
    assert_eq!(after(&["abc|"], "h"), "a|bc");
    assert_eq!(after(&["abc|", "de"], "x"), "a|b\nde");
}

// Registers.

#[test]
fn a_named_register_keeps_its_text_apart_from_the_clipboard() {
    let mut page = page(&["|one", "two", "three"]);
    page.press("\"ayyjyy");
    assert_eq!(page.clipboard.as_deref(), Some("two\n"));
    page.press("j\"ap");
    assert_eq!(page.shown(), "one\ntwo\nthree\n|one");
    // A capital letter adds to the register.
    page.press("gg\"Ayy\"ap");
    assert_eq!(page.shown(), "one\n|one\none\ntwo\nthree\none");
}

#[test]
fn register_0_keeps_the_last_yank_through_deletes() {
    let mut page = page(&["|keep", "gone", "x"]);
    page.press("yyjdd\"0P");
    assert_eq!(page.shown(), "keep\n|keep\nx");
    assert_eq!(page.clipboard.as_deref(), Some("gone\n"));
}

#[test]
fn the_black_hole_register_keeps_nothing() {
    let mut page = page(&["|ab", "cd"]);
    page.press("yy");
    page.press("j\"_dd");
    assert_eq!(page.clipboard.as_deref(), Some("ab\n"));
    assert_eq!(page.shown(), "|ab");
}

#[test]
fn the_plus_register_is_the_clipboard() {
    let mut page = page(&["|ab"]);
    page.clipboard = Some("XY".into());
    page.press("\"+p");
    assert_eq!(page.shown(), "aX|Yb");
    page.press("\"+yy");
    assert_eq!(page.clipboard.as_deref(), Some("aXYb\n"));
}

// Macros.

#[test]
fn a_recorded_macro_plays_back_with_a_count_and_again() {
    let mut page = page(&["|a", "b", "c", "d", "e"]);
    page.press("qqA!<Esc>jq");
    assert_eq!(page.vim.label(), "NORMAL");
    page.press("@q");
    assert_eq!(page.shown(), "a!\nb!\n|c\nd\ne");
    page.press("2@q");
    assert_eq!(page.shown(), "a!\nb!\nc!\nd!\n|e");
    page.press("@@");
    assert_eq!(page.shown(), "a!\nb!\nc!\nd!\ne|!");
}

#[test]
fn the_foot_shows_a_macro_while_it_records() {
    let mut page = page(&["|a"]);
    page.press("qa");
    assert_eq!(page.vim.label(), "NORMAL   recording @a");
    page.press("q");
    assert_eq!(page.vim.label(), "NORMAL");
}

#[test]
fn a_macro_that_plays_itself_stops() {
    let line = "x".repeat(100);
    let mut page = page(&[&line]);
    page.press("qbqqbx@bq");
    assert_eq!(page.shown().len(), 1 + 99);
    // `@b` calls itself, and would take every character; it stops at the
    // depth it may go, each level taking one, and is one undo step.
    page.press("@b");
    assert_eq!(page.shown(), format!("|{}", "x".repeat(99 - 20)));
    page.press("u");
    assert_eq!(page.shown().len(), 1 + 99);
}

#[test]
fn a_counted_macro_stops_where_a_command_fails_and_undoes_as_one() {
    // `j` on the last line fails, so the rest stops, as in Vim. The lines
    // are longer than one character, so the editor's own Down, which goes
    // to the last line's end from there, would have moved the cursor.
    let mut page = page(&["|alpha", "bravo", "charlie", "delta"]);
    page.press("qaddjq");
    assert_eq!(page.shown(), "bravo\n|charlie\ndelta");
    page.press("999@a");
    assert_eq!(page.shown(), "bravo\n|delta");
    page.press("u");
    assert_eq!(
        page.shown().replace('|', ""),
        "bravo\ncharlie\ndelta",
        "one undo step"
    );
    page.press("u");
    assert_eq!(
        page.shown().replace('|', ""),
        "alpha\nbravo\ncharlie\ndelta"
    );

    // `k` on the first line fails too, and doesn't go to its start.
    let mut page = super::tests::page(&["one", "two", "three", "fo|ur"]);
    page.press("qaddkq999@a");
    assert_eq!(page.shown().replace('|', ""), "three");

    // `l` on a line's last character and `h` at its start fail.
    let mut page = super::tests::page(&["|abcdef"]);
    page.press("qalxq999@a");
    assert_eq!(page.shown().replace('|', ""), "ace");
    let mut page = super::tests::page(&["abc|def"]);
    page.press("qahxq999@a");
    assert_eq!(page.shown().replace('|', ""), "def");

    // `dd` on a page of one empty line takes nothing and stops it, so the
    // note's history keeps its text.
    let mut page = super::tests::page(&["|a", "b"]);
    page.press("qaddq");
    page.press("999@a");
    assert_eq!(page.shown(), "|");
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "b");
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "a\nb");
}

#[test]
fn a_register_s_text_is_its_macro() {
    // A yank into a register a macro was recorded in replaces the macro.
    let mut page = page(&["|abc", "lx"]);
    page.press("qaddq");
    assert_eq!(page.shown(), "|lx");
    page.press("\"ay$@a");
    assert_eq!(page.shown(), "|l", "it played `lx`, not `dd`");
    // What `q` records is the register's text too.
    let mut page = super::tests::page(&["|ab"]);
    page.press("qqA!<Esc>q\"qp");
    assert_eq!(
        page.shown().replace('|', ""),
        "ab!A!",
        "its Esc types nothing"
    );
}

#[test]
fn a_macro_records_the_arrows_and_tab() {
    let mut page = page(&["|a", "b", "c"]);
    page.press("qa<Down>ddq");
    assert_eq!(page.shown(), "a\n|c");
    page.press("gg@a");
    assert_eq!(page.shown(), "|a", "it moved down before `dd`");
    let mut cells = super::tests::page(&["table:|a\tb\nc\td"]);
    cells.press("qqi1<Tab>2<Esc>q");
    assert_eq!(cells.shown().replace('|', ""), "1a\tb2\nc\td");
    cells.press("j0@q");
    assert_eq!(cells.shown().replace('|', ""), "1a\tb2\n1c\td2");
}

#[test]
fn at_colon_stops_when_its_pattern_is_not_found_or_the_note_grows_too_long() {
    let mut page = page(&["|abc"]);
    page.press(":s/a/b/<CR>");
    assert_eq!(page.shown().replace('|', ""), "bbc");
    page.press("9999@:");
    assert_eq!(page.shown().replace('|', ""), "bbc");
    assert_eq!(page.vim.typed(), "Pattern not found: a");

    // `:s/a/aa/g` doubles the line each time; past the most a note may
    // grow while `@` plays (4 KB in tests), it stops, as one undo step.
    let mut page = super::tests::page(&["|a"]);
    page.press(":s/a/aa/g<CR>9999@:");
    let text = page.shown().replace('|', "");
    assert_eq!(
        text.len(),
        8192,
        "it stopped after the run that passed 4 KB"
    );
    assert_eq!(page.vim.typed(), "Stopped: the note grew too long");
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "aa");
}

#[test]
fn a_register_s_text_plays_as_keys() {
    let mut page = page(&["|x", "dd"]);
    page.press("j\"ay$k@a");
    assert_eq!(page.shown(), "|dd");
}

// Marks.

#[test]
fn marks_take_the_cursor_back_to_their_place_or_line() {
    let mut page = page(&["ab|cd", "ef", "gh"]);
    page.press("majj`a");
    assert_eq!(page.shown(), "ab|cd\nef\ngh");
    page.press("0jj'a");
    assert_eq!(page.shown(), "|abcd\nef\ngh");
    page.press("jjd'a");
    assert_eq!(page.shown(), "|");
}

#[test]
fn two_quotes_go_back_from_the_last_jump() {
    let mut page = page(&["|a", "b", "c", "d"]);
    page.press("G''");
    assert_eq!(page.shown(), "|a\nb\nc\nd");
    page.press("''");
    assert_eq!(page.shown(), "a\nb\nc\n|d");
}

// The screen.

#[test]
fn h_m_and_l_go_to_the_screen_s_lines() {
    let mut page = page(&["a", "b", "|c", "d", "e", "f", "g"]);
    page.screen = Some((1, 5));
    page.press("H");
    assert_eq!(page.shown(), "a\n|b\nc\nd\ne\nf\ng");
    page.press("L");
    assert_eq!(page.shown(), "a\nb\nc\nd\ne\n|f\ng");
    page.press("M");
    assert_eq!(page.shown(), "a\nb\nc\n|d\ne\nf\ng");
    page.press("2H");
    assert_eq!(page.shown(), "a\nb\n|c\nd\ne\nf\ng");
    page.press("dL");
    assert_eq!(page.shown(), "a\nb\n|g");
}

#[test]
fn ctrl_d_u_f_and_b_move_by_screens() {
    let mut page = page(&["|a", "b", "c", "d", "e", "f", "g", "h", "i"]);
    page.press("<C-d>");
    assert_eq!(page.shown(), "a\nb\n|c\nd\ne\nf\ng\nh\ni");
    page.press("<C-f>");
    assert_eq!(page.shown(), "a\nb\nc\nd\ne\nf\n|g\nh\ni");
    page.press("<C-u>");
    assert_eq!(page.shown(), "a\nb\nc\nd\n|e\nf\ng\nh\ni");
    page.press("<C-b>");
    assert_eq!(page.shown(), "|a\nb\nc\nd\ne\nf\ng\nh\ni");
}

// Insert's Ctrl+W.

#[test]
fn ctrl_w_in_insert_deletes_the_word_before_the_caret() {
    assert_eq!(after(&["one two|"], "a<C-w><Esc>"), "one| ");
    assert_eq!(after(&["one two  |"], "A<C-w><Esc>"), "one| ");
    assert_eq!(after(&["one, two|"], "A<C-w><C-w><Esc>"), "on|e");
    // At a line's start it joins the line before.
    assert_eq!(after(&["ab", "|cd"], "i<C-w><Esc>"), "a|bcd");
}

#[test]
fn ctrl_w_in_normal_stays_the_app_s() {
    let mut page = page(&["|ab"]);
    let mut vim = std::mem::take(&mut page.vim);
    assert!(!vim.key(Key::CtrlW, &mut page));
}

// Search.

#[test]
fn search_reads_vim_s_patterns() {
    assert_eq!(after(&["|cats cat"], "/\\<cat\\><CR>"), "cats |cat");
    assert_eq!(after(&["|a1 b22 c"], "/[0-9]\\{2}<CR>"), "a1 b|22 c");
    assert_eq!(after(&["|x", "foo bar"], "/^f<CR>"), "x\n|foo bar");
    assert_eq!(after(&["ab ab |ab"], "?a.<CR>"), "ab |ab ab");
    // A pattern that can't be read moves nothing and says so.
    let mut page = page(&["|ab"]);
    page.press("/\\(a<CR>");
    assert_eq!(page.shown(), "|ab");
    assert_eq!(page.vim.typed(), "That pattern can't be read");
}

// The command line.

#[test]
fn a_line_number_goes_to_that_line() {
    assert_eq!(after(&["|a", "  b", "c"], ":2<CR>"), "a\n  |b\nc");
    assert_eq!(after(&["|a", "b", "c"], ":$<CR>"), "a\nb\n|c");
}

#[test]
fn substitute_changes_the_line_or_every_line() {
    assert_eq!(after(&["|a a", "a"], ":s/a/b/<CR>"), "|b a\na");
    assert_eq!(after(&["|a a", "a"], ":s/a/b/g<CR>"), "|b b\na");
    assert_eq!(after(&["|a a", "a a"], ":%s/a/b/g<CR>"), "b b\n|b b");
    assert_eq!(
        after(&["|ab-cd"], ":s/\\(\\w\\+\\)-\\(\\w\\+\\)/\\2-\\1/<CR>"),
        "|cd-ab"
    );
    assert_eq!(
        after(&["|one", "two", "three"], ":2,3s/^/- /<CR>"),
        "one\n- two\n|- three"
    );
}

#[test]
fn substitute_is_one_undo_step() {
    let mut page = page(&["|a", "a", "a"]);
    page.press(":%s/a/bb/<CR>");
    assert_eq!(page.shown(), "bb\nbb\n|bb");
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "a\na\na");
}

#[test]
fn substitute_on_the_lines_visual_held() {
    let mut page = page(&["|a", "a", "a"]);
    page.press("Vj:s/a/x/<CR>");
    assert_eq!(page.shown(), "x\n|x\na");
    assert_eq!(page.vim.mode, Mode::Normal);
}

#[test]
fn the_command_line_s_other_commands() {
    let mut page = page(&["|a"]);
    page.press(":w<CR>");
    assert_eq!(page.vim.typed(), "Notes save as you write");
    page.press(":noh<CR>");
    assert!(!page.closed);
    page.press(":frob<CR>");
    assert_eq!(page.vim.typed(), "Not a command: frob");
    page.press(":s/zz/y/<CR>");
    assert_eq!(page.vim.typed(), "Pattern not found: zz");
    page.press(":q<CR>");
    assert!(page.closed);
}

#[test]
fn at_colon_runs_the_last_command_line_again() {
    let mut page = page(&["|a a a"]);
    page.press(":s/a/b/<CR>@:");
    assert_eq!(page.shown(), "|b b a");
}

// Visual block.

#[test]
fn a_block_deletes_and_yanks_its_columns() {
    let mut page = page(&["|abcd", "efgh", "ijkl"]);
    page.press("l<C-v>jjld");
    assert_eq!(page.shown(), "a|d\neh\nil");
    assert_eq!(page.vim.mode, Mode::Normal);
    // A block yanked puts as a block.
    page.press("p");
    assert_eq!(page.shown(), "ad|bc\nehfg\niljk");
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "ad\neh\nil");
}

#[test]
fn a_block_shows_its_name_and_every_line() {
    let mut page = page(&["|abcd", "efgh", "ijkl"]);
    page.press("l<C-v>jl");
    assert_eq!(page.vim.label(), "VISUAL BLOCK");
    assert_eq!(page.selected(), "fg");
    let rows: Vec<String> = page
        .vim
        .block_rows(&page)
        .into_iter()
        .map(|(a, b)| page.doc().text_in(page.doc().range(a, b).unwrap()))
        .collect();
    assert_eq!(rows, ["bc"]);
    page.press("<Esc>");
    assert_eq!(page.vim.label(), "NORMAL");
}

#[test]
fn block_insert_and_append_type_on_every_line() {
    assert_eq!(
        after(&["|abc", "def", "ghi"], "l<C-v>jjI-<Esc>"),
        "a|-bc\nd-ef\ng-hi"
    );
    assert_eq!(
        after(&["|abc", "def", "ghi"], "<C-v>jjA+<Esc>"),
        "a|+bc\nd+ef\ng+hi"
    );
    // `$A` appends at each line's end, and `A` fills a short line.
    assert_eq!(
        after(&["|abc", "d", "efgh"], "<C-v>jj$A;<Esc>"),
        "abc|;\nd;\nefgh;"
    );
    assert_eq!(
        after(&["|abc", "d", "efg"], "ll<C-v>/g<CR>A!<Esc>"),
        "abc|!\nd  !\nefg!"
    );
    // `I` leaves a line that doesn't reach the block.
    assert_eq!(
        after(&["|abc", "d", "efg"], "ll<C-v>/g<CR>I.<Esc>"),
        "ab|.c\nd\nef.g"
    );
}

#[test]
fn block_change_types_on_every_line() {
    assert_eq!(after(&["|abcd", "efgh"], "l<C-v>jlcX<Esc>"), "a|Xd\neXh");
}

#[test]
fn block_case_and_replace_change_only_its_columns() {
    assert_eq!(after(&["|abc", "def"], "l<C-v>jU"), "a|Bc\ndEf");
    assert_eq!(after(&["|abc", "def"], "l<C-v>jrx"), "a|xc\ndxf");
}

#[test]
fn a_block_in_a_table_or_a_card_goes_by_lines() {
    let mut page = page(&["a", "table:|x\ty\nz\tw"]);
    page.press("<C-v>");
    assert_eq!(page.vim.mode, Mode::Visual { line: true });
    assert_eq!(page.vim.label(), "VISUAL LINE");
}

// Tables.

#[test]
fn o_and_capital_o_in_a_table_add_a_row() {
    let mut page = page(&["table:a\tb\n|c\td", "after"]);
    page.press("oX<Esc>");
    assert_eq!(page.shown(), "a\tb\nc\td\n|X\t\nafter");
    page.press("OY<Esc>");
    assert_eq!(page.shown(), "a\tb\nc\td\n|Y\t\nX\t\nafter");
    assert_eq!(page.doc().iter().len(), 2);
}

/// Puts `mark` on `from..to` of the page's first block.
fn mark(page: &mut Page, block: usize, from: u32, to: u32, mark: flumen_model::Mark) {
    let id = page.doc().get(block).unwrap().id();
    let (a, b) = (
        Point {
            block: id,
            offset: from,
        },
        Point {
            block: id,
            offset: to,
        },
    );
    let range = page.doc().range(a, b).unwrap();
    page.selection = Some(Selection::caret(a));
    page.edit(Edit::ToggleMark { range, mark });
}

#[test]
fn case_replace_and_repeat_keep_a_table_s_cells() {
    let text = |page: &Page| page.shown().replace('|', "");
    let rows = "a\tb\tc\nd\te\tf";
    // `~` on a tab changes nothing.
    let mut on_tab = page(&["table:a|\tb\tc\nd\te\tf"]);
    on_tab.press("~");
    assert_eq!(text(&on_tab), rows);
    // `2~` from `a`, and Visual `a` and its tab then `U`.
    for keys in ["2~", "vlU"] {
        let mut p = page(&["table:|a\tb\tc\nd\te\tf"]);
        p.press(keys);
        assert_eq!(text(&p), "A\tb\tc\nd\te\tf", "{keys}");
    }
    // `gUU` and `Vu` keep every cell and a bold last cell's mark.
    let mut bold = page(&["table:|a\tb\tc\nd\te\tf"]);
    mark(&mut bold, 0, 4, 5, flumen_model::Mark::Bold);
    bold.press("gUU");
    assert_eq!(text(&bold), "A\tB\tC\nd\te\tf");
    bold.press("Vu");
    assert_eq!(text(&bold), rows);
    let block = bold.doc().get(0).unwrap();
    assert!(block.marks().covers(4..5, flumen_model::Mark::Bold));
    // `R` over a tab grows the cell, and `Backspace` takes it back.
    let mut replace = page(&["table:a|\tb\tc\nd\te\tf"]);
    replace.press("Rz");
    assert_eq!(text(&replace), "az\tb\tc\nd\te\tf");
    replace.press("<BS><Esc>");
    assert_eq!(text(&replace), rows);
    // `xp` on a tab writes over no cell.
    let mut swap = page(&["table:a|\tb\tc\nd\te\tf"]);
    swap.press("xp");
    assert_eq!(text(&swap), rows);
    // `.` after typing across cells with `Tab` keeps the cells it lands in.
    let mut again = page(&["table:|a\tb\tc\nd\te\tf"]);
    again.press("ix<Tab>y<Esc>");
    assert_eq!(text(&again), "xa\tby\tc\nd\te\tf");
    // `.` writes what Insert spanned, `xa<Tab>y`, into `d`'s cell as one
    // rewrite: the tab becomes a space, `d` stays, and `e` and `f` keep
    // their cells.
    again.press("j0.");
    assert_eq!(text(&again), "xa\tby\tc\nxa byd\te\tf");
}

#[test]
fn substitute_keeps_marks_and_links_and_r_splits_the_line() {
    let marked = |page: &Page, from: u32, to: u32| {
        let block = page.doc().get(0).unwrap();
        block.marks().covers(from..to, flumen_model::Mark::Bold)
    };
    // The new text takes the first replaced character's marks.
    let mut bold = page(&["|see foo"]);
    mark(&mut bold, 0, 4, 7, flumen_model::Mark::Bold);
    bold.press(":s/foo/bar/<CR>");
    assert_eq!(bold.shown().replace('|', ""), "see bar");
    assert!(marked(&bold, 4, 7), "bar is bold as foo was");
    // A match right after bold text stays plain.
    let mut after = page(&["|xfoo"]);
    mark(&mut after, 0, 0, 1, flumen_model::Mark::Bold);
    after.press(":s/foo/bar/<CR>");
    assert_eq!(after.shown().replace('|', ""), "xbar");
    assert!(marked(&after, 0, 1));
    assert!(!marked(&after, 1, 2), "bar stays plain");
    // A link over the whole match goes over what replaces it.
    let mut link = page(&["|see foo"]);
    let id = link.doc().get(0).unwrap().id();
    let (a, b) = (
        Point {
            block: id,
            offset: 4,
        },
        Point {
            block: id,
            offset: 7,
        },
    );
    let range = link.doc().range(a, b).unwrap();
    link.selection = Some(Selection::caret(a));
    let target =
        flumen_model::LinkTarget::Web(flumen_model::WebUrl::parse("https://x.test").unwrap());
    link.edit(Edit::SetLink {
        range,
        link: Some(target.clone()),
    });
    link.press(":s/foo/barry/<CR>");
    let block = link.doc().get(0).unwrap();
    assert_eq!(block.text(), "see barry");
    let spans = block.marks().links();
    assert_eq!(spans.len(), 1);
    assert_eq!((spans[0].start, spans[0].end), (4, 9));
    assert_eq!(spans[0].target, target);
    // `\r` splits the line, as in Vim.
    let mut split = page(&["|ab-cd"]);
    split.press(":s/-/\\r/<CR>");
    assert_eq!(split.shown().replace('|', ""), "ab\ncd");
    assert_eq!(split.doc().iter().len(), 2);
}

#[test]
fn p_in_a_table_puts_into_its_cells() {
    // A row yanked puts as a row below.
    let mut rows = page(&["table:|a\tb\nc\td"]);
    rows.press("yyjp");
    assert_eq!(rows.shown(), "a\tb\nc\td\n|a\tb");
    assert_eq!(rows.doc().iter().len(), 1);
    // Text with a tab goes over the cells from the cursor's.
    let mut cells = page(&["table:|a\tb\nc\td", "x\ty"]);
    cells.clipboard = Some("1\t2".into());
    cells.press("jP");
    assert_eq!(cells.shown().replace('|', ""), "a\tb\n1\t2\nx\ty");
}

// Second review of the tables and Vim fixes.

/// A title and, as the page's last block, a table of one row holding
/// `text`, with the caret at its first cell's start.
fn one_row(text: &str) -> Page {
    let mut page = page(&["# T", text]);
    let block = page.doc().get(1).unwrap().id();
    let at = Point { block, offset: 0 };
    page.selection = Some(Selection::caret(at));
    let range = page.doc().range(at, at).unwrap();
    let cols = text.matches('\t').count() + 1;
    let kind = BlockKind::Table(flumen_model::Table::new(cols, true));
    page.edit(Edit::SetKind { range, kind });
    assert!(page.kinds()[1].is_table());
    assert_eq!(page.doc().get(1).unwrap().text(), text);
    page.selection = Some(Selection::caret(at));
    page
}

fn cell_text(page: &Page) -> String {
    page.doc().get(1).unwrap().text().to_owned()
}

#[test]
fn vim_s_deletes_keep_a_lone_last_table() {
    // `cc`, `S`, and `Vc` on a table of one row empty its cells.
    for keys in ["cc", "S", "Vc"] {
        let mut page = one_row("a\tb");
        page.press(keys);
        assert_eq!(page.vim.mode, Mode::Insert, "{keys}");
        page.press("<Esc>");
        assert!(page.kinds()[1].is_table(), "{keys}");
        assert_eq!(cell_text(&page), "\t", "{keys}");
    }
    // Visual over the whole table and `p` writes over it.
    let mut page = one_row("a\tb");
    page.press("ylv$p");
    assert!(page.kinds()[1].is_table());
    assert_eq!(cell_text(&page), "a\t");
    // On a table of one cell, `x`, `s`, `:s/x//`, and `R z <BS>` on the
    // emptied one each keep it.
    for keys in ["x", "s<Esc>", ":s/x//<CR>", "xRz<BS><Esc>"] {
        let mut page = one_row("x");
        page.press(keys);
        assert!(page.kinds()[1].is_table(), "{keys}");
        assert_eq!(cell_text(&page), "", "{keys}");
    }
    // Without Vim, Backspace over its only character keeps it.
    let mut page = one_row("x");
    let block = page.doc().get(1).unwrap().id();
    page.selection = Some(Selection::caret(Point { block, offset: 1 }));
    page.type_key(Key::Backspace);
    assert!(page.kinds()[1].is_table());
    assert_eq!(cell_text(&page), "");
}

#[test]
fn an_insert_hold_is_released_once_whatever_ends_it() {
    // `R`, then the page loses focus or the tab closes without Esc: the
    // editor lets go of the hold, and only once.
    let mut page = page(&["|abc"]);
    page.press("Rx");
    assert!(page.library.holds_step(page.space));
    assert!(page.vim.let_go(), "Replace held the step");
    page.library.release_step(page.space);
    assert!(!page.library.holds_step(page.space));
    assert!(!page.vim.let_go(), "released once");
    // Esc after that releases no hold it doesn't own.
    page.library.hold_step(page.space);
    page.press("<Esc>");
    assert!(page.library.holds_step(page.space), "someone else's hold");
    page.library.release_step(page.space);

    // Edits after the hold ends are steps of their own.
    let mut page = super::tests::page(&["|abc"]);
    page.press("ix");
    if page.vim.let_go() {
        page.library.release_step(page.space);
    }
    page.press("<Esc>0xx");
    assert_eq!(page.shown().replace('|', ""), "bc");
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "abc", "the second x alone");
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "xabc", "the first x alone");
}

#[test]
fn empty_regions_on_an_empty_line_do_not_stop_a_macro() {
    // `D` on an empty line does nothing and doesn't fail, as in Vim, so
    // `qaDjq` empties every line.
    let mut page = page(&["|abc", "", "def", "ghi"]);
    page.press("qaDjq999@a");
    assert_eq!(page.shown().replace('|', ""), "\n\n\n");
    // `d0`, `d^`, `dh`, and `dl` there change nothing and don't fail.
    // Played back, the `j` after it still runs.
    for keys in ["d0", "d^", "d$", "dh", "dl"] {
        let mut page = super::tests::page(&["|", "", "ab"]);
        page.press(&format!("qq{keys}jq"));
        assert_eq!(page.shown(), "\n|\nab", "{keys}");
        page.press("@q");
        assert_eq!(page.shown(), "\n\n|ab", "{keys}");
    }
    // `dj` on the last line still fails and stops it.
    let mut page = super::tests::page(&["|a", "b"]);
    page.press("qqdjxq");
    page.press("u");
    let mut page = super::tests::page(&["|ab"]);
    page.press("@q");
    assert_eq!(page.shown(), "|ab", "x didn't run");
    // `C` on an empty line starts Insert.
    let mut page = super::tests::page(&["|", "ab"]);
    page.press("Cx<Esc>");
    assert_eq!(page.shown(), "|x\nab");
}

#[test]
fn tab_in_a_macro_s_normal_mode_never_indents_or_moves_focus() {
    // Recorded in Normal, Tab moved to the next cell as the app's; played
    // back it is Vim's, which has no newer jump: nothing moves or changes.
    let mut page = page(&["table:|a\tb\nc\td"]);
    page.press("qa<Tab>q");
    let recorded = page.shown();
    let mut page = super::tests::page(&["table:|a\tb\nc\td"]);
    page.press("@a");
    assert_eq!(page.shown(), "|a\tb\nc\td");
    assert_ne!(page.shown(), recorded);
}

#[test]
fn u_inside_a_macro_takes_back_only_its_own_last_change() {
    let mut page = page(&["|abcd"]);
    page.press("qaxxuq");
    assert_eq!(page.shown().replace('|', ""), "bcd");
    page.press("@a");
    assert_eq!(page.shown().replace('|', ""), "cd");
    // The whole `@a` is still one undo step.
    page.press("u");
    assert_eq!(page.shown().replace('|', ""), "bcd");
    // With nothing of its own to take back, the macro stops there.
    let mut page = super::tests::page(&["|abc"]);
    page.press("xqbuxq");
    assert_eq!(page.shown().replace('|', ""), "bc");
    page.press("@b");
    assert_eq!(page.shown().replace('|', ""), "bc", "u failed first");
}

#[test]
fn down_adds_a_line_after_a_last_code_block_but_j_does_not() {
    let mut page = page(&["code:a|bc"]);
    page.press("j");
    assert_eq!(page.kinds().len(), 1, "j stays");
    page.press("<Down>");
    assert_eq!(
        page.kinds(),
        vec![BlockKind::Code(CodeLang::Plain), BlockKind::Paragraph]
    );
    assert_eq!(page.shown(), "abc\n|");
    // A macro's Down is `j`, which adds no line.
    let mut page = super::tests::page(&["|a", "b"]);
    page.press("qc<Down>q");
    let mut page = super::tests::page(&["code:|abc"]);
    page.press("@c");
    assert_eq!(page.kinds().len(), 1);
}

#[test]
fn a_macro_that_doubles_the_note_stops_at_the_first_key_past_the_limit() {
    // `ggVGyGp@a` doubles the note at each level; the length is checked
    // after each key, so it stops within a doubling of the limit (4 KB in
    // tests) instead of at the depth it may go.
    let line = "a".repeat(63);
    let mut page = page(&[&line]);
    page.press("qaq");
    page.press("qaggVGyGp@aq");
    page.press("u@a");
    let len = page.shown().len();
    assert!(len > 4096, "{len}");
    assert!(len < 2 * (4096 + 64) + 64, "{len}");
    assert_eq!(page.vim.typed(), "Stopped: the note grew too long");

    // A note already past the limit may grow to twice its length.
    let lines: Vec<String> = (0..80).map(|n| format!("{n:0>99}")).collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut page = super::tests::page(&lines);
    let start = page.shown().len();
    assert!(start > 4096);
    page.press("qdYpq50@d");
    assert_eq!(page.shown().len(), start + 51 * 100, "every run played");
    assert_eq!(page.vim.typed(), "");
}
