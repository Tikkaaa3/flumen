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

    fn undo(&mut self) -> bool {
        let now = self.tick();
        let selected = self.library.undo(self.space, now);
        self.step(selected)
    }

    fn redo(&mut self) -> bool {
        let now = self.tick();
        let selected = self.library.redo(self.space, now);
        self.step(selected)
    }

    fn rows(&mut self, dir: Dir, count: usize) {
        let flat = Flat::of(self.doc(), self.blocks());
        let head = flat.at(self.selection.unwrap().head).unwrap();
        let column = head - flat.line_start(head);
        let by = match dir {
            Dir::Back => -(count as isize),
            Dir::Forward => count as isize,
        };
        let line = flat.line_by(head, by);
        let at = flat.snap((line + column).min(flat.line_end(line)));
        self.selection = Some(Selection::caret(flat.point(at)));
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
            if took {
                continue;
            }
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
                _ => continue,
            };
            // Typing joins its undo step as the editor's does.
            self.now -= 4_900;
            self.edit(edit);
        }
        self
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
    };
    let mut caret = None;
    for (n, spec) in blocks.iter().enumerate() {
        let (kind, text) = if let Some(text) = spec.strip_prefix("# ") {
            (BlockKind::Heading(HeadingLevel::One), text)
        } else if let Some(text) = spec.strip_prefix("- ") {
            (BlockKind::Bulleted, text)
        } else if let Some(text) = spec.strip_prefix("code:") {
            (BlockKind::Code(CodeLang::Plain), text)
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
        page.edit(match kind.is_callout() {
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
        assert_eq!(page.doc().block(id).unwrap().kind(), kind, "{spec}");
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
