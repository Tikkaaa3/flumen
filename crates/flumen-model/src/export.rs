use std::collections::HashMap;
use std::ops::Range;

use crate::callout::{Callout, callout_parts};
use crate::code_lang::CodeLang;
use crate::connection::{Connection, End, EndAt, LineStyle, Tint};
use crate::document::{Block, BlockKind, CardParts, Document, HeadingLevel, MAX_DEPTH};
use crate::id::{BlockId, BoxId, ShapeId, SpaceId};
use crate::image::ImageHash;
use crate::ink::{InkAnchor, InkColor};
use crate::marks::{Mark, MarkSet, Marks};
use crate::shape::Shape;
use crate::space::{Layout, Space};
use crate::table::{ColAlign, Table};
use crate::tag::TagColor;
use crate::textbox::TextBox;

/// A rasterized ink drawing to link in the exported Markdown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Drawing {
    /// The block to link this drawing right after, or `None` for the end of
    /// the file.
    pub after: Option<BlockId>,
    pub png: Vec<u8>,
}

/// A file to write into `<name> files/` beside `<name>.md`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Asset {
    pub file_name: String,
    pub source: AssetSource,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AssetSource {
    ImageHash(ImageHash),
    Bytes(Vec<u8>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Bullet,
    Numbered,
    Check,
}

/// Bullets and checklist items both start with `-`, so the AI apps' form
/// keeps them in one list; a numbered list keeps a blank line around it,
/// so it reads back as its own list.
fn dash_list(kind: Option<ListKind>) -> bool {
    matches!(kind, Some(ListKind::Bullet | ListKind::Check))
}

/// The default file stem (`<name>` without `.md`) for a Space: `"Inbox"` for
/// the Inbox, `"Untitled"` when untitled or when stripping forbidden
/// characters leaves nothing, and the sanitized Space title otherwise.
pub fn file_stem(space: &Space) -> String {
    if space.is_inbox() {
        return "Inbox".to_owned();
    }
    match space.title() {
        Some(title) => sanitize_file_stem(title.as_str()),
        None => "Untitled".to_owned(),
    }
}

/// The default `<name>.md` file name for a Space in the save dialog.
pub fn file_name(space: &Space) -> String {
    format!("{}.md", file_stem(space))
}

/// The default `<name>.canvas` file name for a note space in the save dialog.
pub fn canvas_file_name(space: &Space) -> String {
    format!("{}.canvas", file_stem(space))
}

/// The default `<name>.svg` file name for a note space in the save dialog.
pub fn svg_file_name(space: &Space) -> String {
    format!("{}.svg", file_stem(space))
}

/// The default `<name>.png` file name for a note space in the save dialog.
pub fn png_file_name(space: &Space) -> String {
    format!("{}.png", file_stem(space))
}

/// The sibling asset folder name `<name> files` for a `.md` file stem.
pub fn files_dir_name(stem: &str) -> String {
    format!("{stem} files")
}

/// The sibling asset folder name `<name>.canvas files` for a `.canvas` file
/// stem. It is apart from a Markdown export's folder of the same name, since
/// each export removes the assets it doesn't link from its own folder.
pub fn canvas_files_dir_name(stem: &str) -> String {
    format!("{stem}.canvas files")
}

/// Whether `name` is one an export writes into `<name> files/`:
/// `drawing-<n>.png`, or `image-<12 hex>.<ext>` with an extension
/// `sniff_ext` names. A re-export removes only such files, so a file anyone
/// else put in the folder stays.
pub fn is_asset_name(name: &str) -> bool {
    if let Some(n) = name
        .strip_prefix("drawing-")
        .and_then(|rest| rest.strip_suffix(".png"))
    {
        return !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit());
    }
    name.strip_prefix("image-")
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(hex, ext)| {
            hex.len() == 12
                && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                && matches!(ext, "png" | "jpg" | "gif" | "webp" | "bmp")
        })
}

/// Strips characters Windows forbids in file and folder names, trims outer
/// whitespace and trailing dots, and falls back to `"Untitled"` when empty.
/// A name Windows keeps for a device, as `NUL` or `com1.notes`, gets a `_`
/// after the part before its first `.`, so it names a file.
pub fn sanitize_file_stem(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !is_windows_forbidden(*c)).collect();
    let trimmed = cleaned
        .trim_start()
        .trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    if trimmed.is_empty() {
        return "Untitled".to_owned();
    }
    let base_len = trimmed.find('.').unwrap_or(trimmed.len());
    let base = &trimmed[..base_len];
    if is_device_name(base.trim_end()) {
        let base = base.trim_end();
        return format!("{base}_{}", &trimmed[base_len..]);
    }
    trimmed.to_owned()
}

/// A name Windows keeps for a device, in any case: `CON`, `PRN`, `AUX`,
/// `NUL`, and `COM` or `LPT` with a digit or a superscript one, two, or
/// three.
fn is_device_name(base: &str) -> bool {
    let upper = base.to_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut chars = rest.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
    )
}

fn is_windows_forbidden(c: char) -> bool {
    c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

/// Sniffs the file extension (`"png"`, `"jpg"`, `"gif"`, `"webp"`, or `"bmp"`)
/// from an image file's header bytes.
pub fn sniff_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else {
        None
    }
}

/// How a Q&A card goes out as Markdown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cards {
    /// `**Q:** question` and `**A:** answer`, as the app exports them.
    Labelled,
    /// `?? question` with the answer on the lines below, as the AI apps'
    /// tools write them, where that reads back as the same card. The AI
    /// apps' form also keeps list items of different kinds together, with no
    /// blank line between, as an agent writes them.
    Shorthand,
}

/// Exports `doc` and `drawings` as UTF-8 Markdown with LF line endings and a
/// trailing newline, returning the Markdown text and the assets to write into
/// `<stem> files/`.
pub fn markdown<'a, E>(
    doc: &Document,
    stem: &str,
    drawings: Vec<Drawing>,
    ext_of: impl FnMut(ImageHash) -> E,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    markdown_with(doc, stem, drawings, ext_of, Cards::Labelled)
}

/// `markdown`, with Q&A cards written as `cards` says.
pub fn markdown_with<'a, E>(
    doc: &Document,
    stem: &str,
    drawings: Vec<Drawing>,
    ext_of: impl FnMut(ImageHash) -> E,
    cards: Cards,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let style = Style {
        cards,
        titles: LinkNames::Text,
        files: None,
    };
    markdown_in(doc, &files_dir_name(stem), drawings, ext_of, style)
}

/// A visible note's title and the path the AI apps' tools name it by, or
/// `None` for a note Flumen no longer holds. A note the caller may not
/// name gives its title and an empty path: a link to it reads as plain
/// text, and as "private note" where its text is that title, which the
/// caller may not learn.
pub type NotePaths<'a> = &'a dyn Fn(SpaceId) -> Option<(String, String)>;

/// What a link to a note the caller may not see reads as, where its text
/// would be that note's title.
pub const PRIVATE_LINK: &str = "private note";

/// `markdown_with` in the AI apps' form, each note link whose text isn't
/// its note's title as `[[Folder/Title|text]]`, which links again when
/// copied into another note.
pub fn ai_markdown<'a, E>(
    doc: &Document,
    stem: &str,
    paths: NotePaths<'_>,
    ext_of: impl FnMut(ImageHash) -> E,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let style = Style {
        cards: Cards::Shorthand,
        titles: LinkNames::Paths(paths),
        files: None,
    };
    markdown_in(doc, &files_dir_name(stem), vec![], ext_of, style)
}

/// What a reader may not see: the title of a note it may not see, or
/// `None` for a note it may see, or that Flumen no longer holds.
pub type HiddenNotes<'a> = &'a dyn Fn(SpaceId) -> Option<String>;

/// `markdown_with`, a link to a note `hidden` names showing no link and not
/// that note's title (its words when someone wrote others, else
/// [`PRIVATE_LINK`]), and a note card to one as `note card`. For text one
/// note gives an AI app that names other notes: Connect's copies of
/// Preferences and Skills, and an `Index` in the context.
pub fn markdown_hiding<'a, E>(
    doc: &Document,
    stem: &str,
    hidden: HiddenNotes<'_>,
    ext_of: impl FnMut(ImageHash) -> E,
    cards: Cards,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let style = Style {
        cards,
        titles: LinkNames::Hiding(hidden),
        files: None,
    };
    markdown_in(doc, &files_dir_name(stem), vec![], ext_of, style)
}

/// `text`, whose links `marks` holds, as plain text with each link to a
/// note `hidden` names read as [`PRIVATE_LINK`] where its words are that
/// note's title, which a link takes again on every rename; words someone
/// wrote stay. For a line or a preview of one note's text.
pub fn hide_links<'t>(
    text: &'t str,
    marks: &Marks,
    hidden: HiddenNotes<'_>,
) -> std::borrow::Cow<'t, str> {
    let mut links: Vec<(usize, usize, SpaceId)> = marks
        .links()
        .iter()
        .filter_map(|link| Some((link.start as usize, link.end as usize, link.target.note()?)))
        .collect();
    links.sort_unstable_by_key(|(start, end, _)| (*start, *end));
    let mut out = String::new();
    let mut at = 0;
    for (start, end, note) in links {
        if start < at
            || end > text.len()
            || !text.is_char_boundary(start)
            || !text.is_char_boundary(end)
        {
            continue;
        }
        let Some(title) = hidden(note) else {
            continue;
        };
        let words = &text[start..end];
        if words.trim().is_empty() || words.trim() != title.trim() {
            continue;
        }
        let lead = words.len() - words.trim_start().len();
        let trail = words.len() - words.trim_end().len();
        out.push_str(&text[at..start + lead]);
        out.push_str(PRIVATE_LINK);
        at = end - trail;
    }
    if at == 0 && out.is_empty() {
        return std::borrow::Cow::Borrowed(text);
    }
    out.push_str(&text[at..]);
    std::borrow::Cow::Owned(out)
}

/// The title each note a link goes to has now, or `None` for a note Flumen
/// no longer holds.
pub type NoteTitles<'a> = &'a dyn Fn(SpaceId) -> Option<String>;

/// A note as **Export all notes...** writes it: `markdown` with no
/// drawings, its images named from `files_dir` (such as `files` or
/// `../files`), and each note link whose text isn't its note's title now
/// as `[[Title|text]]`, so Obsidian finds the note and shows the text.
pub fn vault_markdown<'a, E>(
    doc: &Document,
    files_dir: &str,
    titles: NoteTitles<'_>,
    ext_of: impl FnMut(ImageHash) -> E,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let style = Style {
        cards: Cards::Labelled,
        titles: LinkNames::Titles(titles),
        files: None,
    };
    markdown_in(doc, files_dir, vec![], ext_of, style)
}

/// How a note's text goes out: its cards' form, and the titles of the
/// notes its links go to, when known.
#[derive(Clone, Copy)]
struct Style<'t> {
    cards: Cards,
    titles: LinkNames<'t>,
    /// The path of each note's file in an export of every note, which a
    /// note card's file node names. `None` names it by its title.
    files: Option<NoteTitles<'t>>,
}

/// What a note link names besides its text.
#[derive(Clone, Copy)]
enum LinkNames<'t> {
    /// Only its text.
    Text,
    /// Only its text, but none of a note the reader may not see.
    Hiding(HiddenNotes<'t>),
    /// Its note's title, when that isn't its text.
    Titles(NoteTitles<'t>),
    /// Its note's path, when its title isn't its text.
    Paths(NotePaths<'t>),
}

fn markdown_in<'a, E>(
    doc: &Document,
    files_dir: &str,
    drawings: Vec<Drawing>,
    mut ext_of: impl FnMut(ImageHash) -> E,
    style: Style<'_>,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let cards = style.cards;
    let blocks = ordered_blocks(doc);
    let mut drawings_after: HashMap<Option<BlockId>, Vec<Vec<u8>>> = HashMap::new();
    for drawing in drawings {
        drawings_after
            .entry(drawing.after)
            .or_default()
            .push(drawing.png);
    }

    let mut assets: Vec<Asset> = Vec::new();
    let mut image_names: HashMap<ImageHash, String> = HashMap::new();
    let mut next_drawing: usize = 1;
    let mut out = String::new();
    let mut prev_item: Option<(Option<BoxId>, Option<ListKind>)> = None;
    let mut prev_depth = 0;
    let mut lists = Lists::default();

    for block in blocks {
        let (number, indent) = lists.next(block);

        if let Some((rendered, list_kind)) = format_block(
            block,
            number,
            files_dir,
            &mut image_names,
            &mut assets,
            &mut ext_of,
            style,
        ) {
            match prev_item {
                None => {}
                Some((prev_box, prev_list))
                    if prev_box == block.textbox()
                        && list_kind.is_some()
                        && (prev_list == list_kind
                            || (prev_list.is_some() && (block.depth() > 0 || prev_depth > 0))
                            || (cards == Cards::Shorthand
                                && dash_list(prev_list)
                                && dash_list(list_kind))) =>
                {
                    out.push('\n');
                }
                Some(_) => {
                    out.push_str("\n\n");
                }
            }
            out.push_str(&" ".repeat(indent));
            // A divider first in the file is `***`, since a `---` there
            // could read back as the start of front matter.
            match out.is_empty() && block.kind() == BlockKind::Divider {
                true => out.push_str("***"),
                false => out.push_str(&rendered),
            }
            prev_item = Some((block.textbox(), list_kind));
            prev_depth = block.depth();
        }

        if let Some(pngs) = drawings_after.remove(&Some(block.id())) {
            for png in pngs {
                emit_drawing(
                    png,
                    block.textbox(),
                    files_dir,
                    &mut next_drawing,
                    &mut assets,
                    &mut out,
                    &mut prev_item,
                );
            }
        }
    }

    if let Some(pngs) = drawings_after.remove(&None) {
        for png in pngs {
            emit_drawing(
                png,
                None,
                files_dir,
                &mut next_drawing,
                &mut assets,
                &mut out,
                &mut prev_item,
            );
        }
    }

    if !out.is_empty() {
        out.push('\n');
    }

    (out, assets)
}

/// How tall a text node is drawn, in canvas units, per line of text and for
/// the room between blocks. A `.canvas` file stores every node's height, and
/// the model has no shaped text, so a box's height is estimated from its
/// characters at about 8 units each.
const NODE_LINE: f32 = 26.;
const NODE_GAP: f32 = 8.;
const NODE_CHAR: f32 = 8.;
const NODE_MIN_HEIGHT: f32 = 60.;

/// Exports a note space as a JSON Canvas 1.0 file, the open format of
/// Obsidian's canvas: a group node for each frame, first so it lies under
/// the rest, a text node for each text box, a file node for each image, and
/// an edge for each connection. A node's colour is its box's background,
/// or its border's when it has none. JSON Canvas has no gradients, so a
/// gradient gives its first colour, the one it starts from, and a shape's
/// `fillColor` is that colour too. Returns the file's text and the images
/// to write into `<stem>.canvas files/`, which file nodes name by relative
/// path.
pub fn json_canvas<'a, E>(
    doc: &Document,
    stem: &str,
    ext_of: impl FnMut(ImageHash) -> E,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let style = Style {
        cards: Cards::Labelled,
        titles: LinkNames::Text,
        files: None,
    };
    canvas_in(doc, &canvas_files_dir_name(stem), ext_of, style)
}

/// A note space as **Export all notes...** writes it: `json_canvas` with its
/// images named from `files_dir`, its note links as `vault_markdown`
/// writes them, and each note card as a file node naming its note's file
/// by the path `files` gives, from the export's top.
pub fn vault_canvas<'a, E>(
    doc: &Document,
    files_dir: &str,
    titles: NoteTitles<'_>,
    files: NoteTitles<'_>,
    ext_of: impl FnMut(ImageHash) -> E,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let style = Style {
        cards: Cards::Labelled,
        titles: LinkNames::Titles(titles),
        files: Some(files),
    };
    canvas_in(doc, files_dir, ext_of, style)
}

fn canvas_in<'a, E>(
    doc: &Document,
    files_dir: &str,
    mut ext_of: impl FnMut(ImageHash) -> E,
    style: Style<'_>,
) -> (String, Vec<Asset>)
where
    E: Into<Option<&'a str>>,
{
    let mut assets = Vec::new();
    let mut image_names = HashMap::new();
    let mut boxes: Vec<&TextBox> = doc.boxes().collect();
    boxes.sort_by_key(|textbox| (textbox.seq(), textbox.id()));
    let nodes: Vec<String> = boxes
        .into_iter()
        .map(|textbox| {
            let blocks: Vec<&Block> = doc
                .box_blocks(textbox.id())
                .into_iter()
                .flatten()
                .filter_map(|ix| doc.get(ix))
                .collect();
            let [x, y] = textbox.origin();
            let width = textbox.width();
            let image = blocks.iter().find_map(|block| match block.kind() {
                BlockKind::Image { image, .. } => Some(image),
                _ => None,
            });
            let least = |guess: f32| match textbox.min_height() {
                Some(least) => guess.max(least + doc.box_pad(textbox.id())[1] * 2.),
                None => guess,
            };
            let card = blocks.iter().find(|block| block.kind().is_embed());
            let (kind, height) = match (image, card) {
                (_, Some(card)) => (card_node(card, style), least(NODE_MIN_HEIGHT)),
                (Some(image), None) => {
                    let (w, h) = (image.size.width.get(), image.size.height.get());
                    let name =
                        image_file_name(image.hash, &mut image_names, &mut assets, &mut ext_of);
                    let file = format!("{files_dir}/{name}");
                    let height = width * h as f32 / w as f32;
                    (
                        format!("\"type\":\"file\",\"file\":{}", json_string(&file)),
                        height,
                    )
                }
                (None, None) => {
                    let text = box_text(
                        &blocks,
                        files_dir,
                        &mut image_names,
                        &mut assets,
                        &mut ext_of,
                        style,
                    );
                    // A box that keeps a least height writes it, as a read
                    // gives it, with its frame's padding; its text, when the
                    // guess says it runs taller, still wins.
                    let guess = text_node_height(&blocks, width);
                    let text_box = doc.box_holds(textbox.id()) == crate::BoxHolds::Text;
                    let height = match textbox.min_height().filter(|_| text_box) {
                        Some(least) => guess.max(least + doc.box_pad(textbox.id())[1] * 2.),
                        None => guess,
                    };
                    (
                        format!("\"type\":\"text\",\"text\":{}", json_string(&text)),
                        height,
                    )
                }
            };
            let tint = textbox.fill().map(|fill| fill.color).or(textbox.border());
            let color = tint.map_or(String::new(), |tint| match canvas_color(tint) {
                Some(color) => format!(",\"color\":{}", json_string(&color)),
                None => String::new(),
            });
            format!(
                "{{\"id\":{},{kind},\"x\":{},\"y\":{},\"width\":{},\"height\":{}{color}}}",
                json_string(&node_id(textbox.id())),
                x.round() as i64,
                y.round() as i64,
                width.round() as i64,
                height.round() as i64,
            )
        })
        .collect();
    let mut shapes: Vec<&Shape> = doc
        .shapes()
        .filter(|shape| matches!(shape.anchor(), InkAnchor::Canvas { .. }))
        .collect();
    shapes.sort_by_key(|shape| (shape.seq(), shape.id()));
    let (frames, shapes): (Vec<&Shape>, Vec<&Shape>) = shapes
        .into_iter()
        .partition(|shape| shape.kind().is_frame());
    let nodes: Vec<String> = frames.into_iter().map(group_json).chain(nodes).collect();
    let shape_items: Vec<String> = shapes.into_iter().map(shape_json).collect();

    let mut connections: Vec<&Connection> = doc.connections().collect();
    connections.sort_by_key(|connection| (connection.seq(), connection.id()));
    let edges: Vec<String> = connections.into_iter().filter_map(edge).collect();
    let list = |items: &[String]| match items {
        [] => "[]".to_owned(),
        items => format!("[\n\t\t{}\n\t]", items.join(",\n\t\t")),
    };
    let json = if shape_items.is_empty() {
        format!(
            "{{\n\t\"nodes\":{},\n\t\"edges\":{}\n}}\n",
            list(&nodes),
            list(&edges)
        )
    } else {
        format!(
            "{{\n\t\"nodes\":{},\n\t\"shapes\":{},\n\t\"edges\":{}\n}}\n",
            list(&nodes),
            list(&shape_items),
            list(&edges)
        )
    };
    (json, assets)
}

/// A note card as a file node naming its note's file, by the path an
/// export of every note gives it or else by its title, and a link card as
/// a link node. A link node has no title of its own, so a link card's goes
/// in `title`, which other readers pass over and Flumen reads back.
fn card_node(card: &Block, style: Style<'_>) -> String {
    match card.kind() {
        BlockKind::NoteCard { target } => {
            let file = style
                .files
                .and_then(|files| files(target))
                .unwrap_or_else(|| {
                    let title = match style.titles {
                        LinkNames::Titles(titles) => titles(target),
                        _ => None,
                    };
                    let title = title.or_else(|| card.card_title().map(str::to_owned));
                    // No file of it is written, so the node names it as its
                    // title reads, brackets and bars kept, for an import to find
                    // it by; only a path's separators go.
                    let title: String = title
                        .as_deref()
                        .unwrap_or("Untitled")
                        .chars()
                        .filter(|c| !matches!(c, '/' | '\\') && !c.is_control())
                        .collect();
                    match title.trim() {
                        "" => "Untitled.md".to_owned(),
                        title => format!("{title}.md"),
                    }
                });
            format!("\"type\":\"file\",\"file\":{}", json_string(&file))
        }
        _ => {
            let url = card.url().unwrap_or_default();
            // A blank title shows the address, which then names no title.
            let title = match card.text().trim() {
                "" => String::new(),
                title if title == url => String::new(),
                title => format!(",\"title\":{}", json_string(title)),
            };
            format!("\"type\":\"link\",\"url\":{}{title}", json_string(url))
        }
    }
}

/// A box's id in a `.canvas` file, which is any string unique in the file.
fn node_id(id: BoxId) -> String {
    id.to_string().replace('-', "")
}

/// A shape's id in a `.canvas` file.
fn shape_id(id: ShapeId) -> String {
    id.to_string().replace('-', "")
}

/// A frame as a JSON Canvas group node, titled with its label and coloured
/// with its edge.
fn group_json(shape: &Shape) -> String {
    let origin = match shape.anchor() {
        InkAnchor::Canvas { origin } => origin,
        _ => [0., 0.],
    };
    let ([x, y], [w, h]) = (shape.at(), shape.size());
    let color = stroke_canvas_color(shape.look().stroke).map_or(String::new(), |color| {
        format!(",\"color\":{}", json_string(&color))
    });
    format!(
        "{{\"id\":{},\"type\":\"group\",\"x\":{},\"y\":{},\"width\":{},\"height\":{},\"label\":{}{color}}}",
        json_string(&shape_id(shape.id())),
        (origin[0] + x).round() as i64,
        (origin[1] + y).round() as i64,
        w.round() as i64,
        h.round() as i64,
        json_string(shape.title()),
    )
}

fn shape_json(shape: &Shape) -> String {
    let origin = match shape.anchor() {
        InkAnchor::Canvas { origin } => origin,
        _ => [0., 0.],
    };
    let at = shape.at();
    let size = shape.size();
    let look = shape.look();
    let x = origin[0] + at[0];
    let y = origin[1] + at[1];
    let angle = if shape.angle().abs() < 1e-6 {
        String::new()
    } else {
        format!(",\"angle\":{:.4}", shape.angle())
    };
    let round = if look.round { ",\"round\":true" } else { "" };
    let opacity = if look.opacity == 100 {
        String::new()
    } else {
        format!(",\"opacity\":{}", look.opacity)
    };
    format!(
        "{{\"id\":{},\"kind\":{},\"x\":{},\"y\":{},\"width\":{},\"height\":{}{angle},\"strokeColor\":{},\"fill\":{},\"fillColor\":{},\"strokeWidth\":{},\"dash\":{},\"rough\":{}{round}{opacity}}}",
        json_string(&shape_id(shape.id())),
        json_string(shape.kind().key()),
        x.round() as i64,
        y.round() as i64,
        size[0].round() as i64,
        size[1].round() as i64,
        json_string(&look.stroke.key()),
        json_string(look.fill.key()),
        json_string(&look.fill_color.key()),
        json_string(look.width.key()),
        json_string(look.dash.key()),
        json_string(look.rough.key()),
    )
}

fn edge(connection: &Connection) -> Option<String> {
    let origin = match connection.anchor() {
        InkAnchor::Canvas { origin } => origin,
        _ => return None,
    };
    let (from, to) = (connection.from(), connection.to());
    let from_fields = edge_end_fields("from", from, origin);
    let to_fields = edge_end_fields("to", to, origin);
    let color = stroke_canvas_color(connection.look().stroke).map_or(String::new(), |color| {
        format!(",\"color\":{}", json_string(&color))
    });
    let label = match connection.label() {
        "" => String::new(),
        label => format!(",\"label\":{}", json_string(label)),
    };
    let line = match connection.line() {
        LineStyle::Curve => String::new(),
        other => format!(",\"lineStyle\":{}", json_string(other.key())),
    };
    Some(format!(
        "{{\"id\":{},{from_fields},{to_fields}{color}{label}{line}}}",
        json_string(&connection.id().to_string().replace('-', "")),
    ))
}

fn edge_end_fields(prefix: &str, end: End, origin: [f32; 2]) -> String {
    let head = json_string(end.head.key());
    match end.at {
        EndAt::Box { textbox, side } => format!(
            "\"{prefix}Node\":{},\"{prefix}Side\":{},\"{prefix}End\":{head}",
            json_string(&node_id(textbox)),
            json_string(side.key()),
        ),
        EndAt::Shape { shape, side } => format!(
            "\"{prefix}Shape\":{},\"{prefix}Side\":{},\"{prefix}End\":{head}",
            json_string(&shape_id(shape)),
            json_string(side.key()),
        ),
        EndAt::Free { at } => format!(
            "\"{prefix}Point\":[{},{}],\"{prefix}End\":{head}",
            (origin[0] + at[0]).round() as i64,
            (origin[1] + at[1]).round() as i64,
        ),
    }
}

/// A tint as a `.canvas` colour: the format's six numbered presets where one
/// matches, a hex colour for the two it lacks and for an exact colour, and
/// no colour for the text's, which the reader's own theme draws.
/// A frame's or line's edge colour in a `.canvas` file. An exact colour,
/// which reads back from the database as a custom one, stays its hex.
fn stroke_canvas_color(stroke: InkColor) -> Option<String> {
    match stroke {
        InkColor::Tint(tint) => canvas_color(tint),
        InkColor::Custom(rgb) => Some(crate::ink::hex(rgb)),
        _ => None,
    }
}

fn canvas_color(tint: Tint) -> Option<String> {
    let color = match tint {
        Tint::Text => return None,
        Tint::Hex(rgb) => return Some(crate::ink::hex(rgb)),
        Tint::Tag(color) => color,
    };
    Some(
        match color {
            TagColor::Red => "1",
            TagColor::Orange => "2",
            TagColor::Yellow => "3",
            TagColor::Green => "4",
            TagColor::Teal => "5",
            TagColor::Purple => "6",
            TagColor::Blue => "#2b4f9b",
            TagColor::Pink => "#963a68",
        }
        .to_owned(),
    )
}

/// Renders a Canvas text box's blocks as Markdown, preserving inline marks,
/// paragraph breaks, lists, checklists, widened code fences, and flashcards,
/// as the AI apps' tools read them (Q&A cards in the `??` form). A note
/// card reads `note card` and nothing of its note, which the tools name
/// apart, only when the caller may see it.
pub fn box_markdown(doc: &Document, id: BoxId) -> String {
    let blocks: Vec<&Block> = doc
        .box_blocks(id)
        .into_iter()
        .flatten()
        .filter_map(|ix| doc.get(ix))
        .collect();
    let mut image_names = HashMap::new();
    let mut assets = Vec::new();
    let mut ext_of = |_: ImageHash| "png";
    box_text(
        &blocks,
        "files",
        &mut image_names,
        &mut assets,
        &mut ext_of,
        Style {
            cards: Cards::Shorthand,
            titles: LinkNames::Paths(&|_| None),
            files: None,
        },
    )
}

/// A text box's blocks as Markdown, with list items on neighbouring lines.
fn box_text<'a, E>(
    blocks: &[&Block],
    files_dir: &str,
    image_names: &mut HashMap<ImageHash, String>,
    assets: &mut Vec<Asset>,
    ext_of: &mut impl FnMut(ImageHash) -> E,
    style: Style<'_>,
) -> String
where
    E: Into<Option<&'a str>>,
{
    let mut out = String::new();
    let mut lists = Lists::default();
    let mut prev: Option<(Option<ListKind>, u8)> = None;
    for block in blocks {
        let (number, indent) = lists.next(block);
        let Some((rendered, list)) =
            format_block(block, number, files_dir, image_names, assets, ext_of, style)
        else {
            continue;
        };
        match prev {
            None => {}
            Some((before, depth))
                if list.is_some()
                    && (before == list
                        || (before.is_some() && (block.depth() > 0 || depth > 0))) =>
            {
                out.push('\n')
            }
            Some(_) => out.push_str("\n\n"),
        }
        out.push_str(&" ".repeat(indent));
        out.push_str(&rendered);
        prev = Some((list, block.depth()));
    }
    out
}

/// The numbers and indents of list lines as Markdown writes them. Each
/// depth counts on its own, as `Document::markers` counts, and a line a
/// level in starts under the text of the line it sits in, so any
/// CommonMark reader nests it there.
#[derive(Default)]
struct Lists {
    numbers: [u32; MAX_DEPTH as usize + 1],
    /// Where a line at each depth starts, from its parent's text.
    columns: [usize; MAX_DEPTH as usize + 2],
    /// The depth of the list line just written, if the last line was one.
    above: Option<usize>,
    textbox: Option<Option<BoxId>>,
}

impl Lists {
    /// `block`'s number, 0 unless it is a numbered line, and how many
    /// spaces it is indented.
    fn next(&mut self, block: &Block) -> (u32, usize) {
        if self.textbox != Some(block.textbox()) {
            *self = Lists {
                textbox: Some(block.textbox()),
                ..Lists::default()
            };
        }
        if !block.kind().is_list() {
            self.numbers = Default::default();
            self.columns = Default::default();
            self.above = None;
            return (0, 0);
        }
        // Markdown nests a line only under a line it can sit in, so a line
        // more than one level past the one above it is written one level
        // past it, and a first line at the top.
        let depth = (block.depth().min(MAX_DEPTH) as usize).min(self.above.map_or(0, |up| up + 1));
        self.above = Some(depth);
        for deeper in &mut self.numbers[depth + 1..] {
            *deeper = 0;
        }
        let number = match block.kind() {
            BlockKind::Numbered => {
                self.numbers[depth] += 1;
                self.numbers[depth]
            }
            _ => {
                self.numbers[depth] = 0;
                0
            }
        };
        let indent = match self.columns[depth] {
            0 if depth > 0 => 2 * depth,
            column => column,
        };
        let marker = match number {
            0 => 2,
            n => n.to_string().len() + 2,
        };
        self.columns[depth + 1] = indent + marker;
        for deeper in &mut self.columns[depth + 2..] {
            *deeper = 0;
        }
        (number, indent)
    }
}

/// The depth a list line indented `indent` spaces takes below `before`,
/// the blocks above it in order, read as `Lists` writes depths: the
/// deepest level, at most one past the line above, whose lines start at
/// or before that column.
pub(crate) fn depth_at_indent<'a>(
    before: impl IntoIterator<Item = &'a Block>,
    indent: usize,
) -> u8 {
    let mut lists = Lists::default();
    for block in before {
        lists.next(block);
    }
    let most = lists.above.map_or(0, |up| up + 1).min(MAX_DEPTH as usize);
    (0..=most)
        .rev()
        .find(|&depth| match lists.columns[depth] {
            0 if depth > 0 => 2 * depth <= indent,
            column => column <= indent,
        })
        .unwrap_or(0) as u8
}

fn text_node_height(blocks: &[&Block], width: f32) -> f32 {
    let per_line = (width / NODE_CHAR).max(1.);
    let lines: f32 = blocks
        .iter()
        .map(|block| {
            block
                .text()
                .split('\n')
                .map(|line| (line.chars().count() as f32 / per_line).ceil().max(1.))
                .sum::<f32>()
        })
        .sum();
    let gaps = blocks.len().saturating_sub(1) as f32;
    (lines * NODE_LINE + gaps * NODE_GAP).max(NODE_MIN_HEIGHT)
}

/// `text` as a JSON string.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn ordered_blocks(doc: &Document) -> Vec<&Block> {
    match doc.layout() {
        Layout::Pages => doc.iter().map(|(block, _)| block).collect(),
        Layout::Pdf => vec![],
        Layout::Canvas => {
            let mut boxes: Vec<&TextBox> = doc.boxes().collect();
            boxes.sort_by(|a, b| {
                let [ax, ay] = a.origin();
                let [bx, by] = b.origin();
                ay.total_cmp(&by)
                    .then_with(|| ax.total_cmp(&bx))
                    .then_with(|| a.seq().cmp(&b.seq()))
                    .then_with(|| a.id().cmp(&b.id()))
            });
            boxes
                .into_iter()
                .flat_map(|textbox| doc.box_blocks(textbox.id()).into_iter().flatten())
                .filter_map(|ix| doc.get(ix))
                .collect()
        }
    }
}

fn emit_drawing(
    png: Vec<u8>,
    textbox: Option<BoxId>,
    files_dir: &str,
    next_drawing: &mut usize,
    assets: &mut Vec<Asset>,
    out: &mut String,
    prev_item: &mut Option<(Option<BoxId>, Option<ListKind>)>,
) {
    let file_name = format!("drawing-{}.png", *next_drawing);
    *next_drawing += 1;
    if prev_item.is_some() {
        out.push_str("\n\n");
    }
    out.push_str(&format!("![](<{files_dir}/{file_name}>)"));
    assets.push(Asset {
        file_name,
        source: AssetSource::Bytes(png),
    });
    *prev_item = Some((textbox, None));
}

fn format_block<'a, E>(
    block: &Block,
    number: u32,
    files_dir: &str,
    image_names: &mut HashMap<ImageHash, String>,
    assets: &mut Vec<Asset>,
    ext_of: &mut impl FnMut(ImageHash) -> E,
    style: Style<'_>,
) -> Option<(String, Option<ListKind>)>
where
    E: Into<Option<&'a str>>,
{
    let titles = style.titles;
    let text = block.text();
    let marks = block.marks();
    let full = 0..text.len() as u32;
    match block.kind() {
        BlockKind::Paragraph => {
            if text.is_empty() {
                return None;
            }
            Some((format_inline(text, marks, full, titles), None))
        }
        BlockKind::Heading(level) => {
            let hashes = match level {
                HeadingLevel::One => "#",
                HeadingLevel::Two => "##",
                HeadingLevel::Three => "###",
            };
            // A heading's text isn't at a line start: `# 1. Intro` stays.
            let body = format_inline_at(text, marks, full, false, titles);
            Some((prefixed(hashes, &body), None))
        }
        BlockKind::Bulleted => {
            let body = format_inline(text, marks, full, titles);
            Some((format!("- {body}"), Some(ListKind::Bullet)))
        }
        BlockKind::Numbered => {
            let body = format_inline(text, marks, full, titles);
            Some((format!("{number}. {body}"), Some(ListKind::Numbered)))
        }
        BlockKind::Check { done } => {
            let box_mark = if done { "- [x]" } else { "- [ ]" };
            // Nor is a checklist item's, after its `[ ]`: `- [ ] 1. Ship` stays.
            let body = format_inline_at(text, marks, full, false, titles);
            Some((format!("{box_mark} {body}"), Some(ListKind::Check)))
        }
        BlockKind::Code(lang) => {
            let fence = "`".repeat((longest_backtick_run(text) + 1).max(3));
            let info = match lang {
                CodeLang::Plain => "",
                _ => lang.key(),
            };
            let rendered = if text.is_empty() {
                format!("{fence}{info}\n{fence}")
            } else {
                format!("{fence}{info}\n{text}\n{fence}")
            };
            Some((rendered, None))
        }
        BlockKind::Card => Some((format_card(text, marks, style), None)),
        BlockKind::Quote => Some((
            prefixed(">", &format_inline(text, marks, full, titles)),
            None,
        )),
        // Blocks are parted by a blank line, so `---` never sits right
        // under a paragraph, where it would read back as a heading.
        BlockKind::Divider => Some(("---".to_owned(), None)),
        BlockKind::Callout(callout) => Some((format_callout(callout, text, marks, titles), None)),
        BlockKind::Table(table) => Some((format_table(table, text, marks, titles), None)),
        BlockKind::Image { image, .. } => {
            let file_name = image_file_name(image.hash, image_names, assets, ext_of);
            let alt = escape_alt(block.alt());
            Some((format!("![{alt}](<{files_dir}/{file_name}>)"), None))
        }
        BlockKind::NoteCard { target } => Some((format_note_card(block, target, titles), None)),
        BlockKind::LinkCard => {
            let url = block.url().unwrap_or_default();
            Some((
                format!(
                    "[{}]({})",
                    format_marks(text, marks, full, false),
                    link_destination(url)
                ),
                None,
            ))
        }
    }
}

/// A note card as a link to its note: `[[Title]]` with the title its note
/// has now, or the one it last showed. In the AI apps' form it names the
/// note's path, and a note the caller may not name reads as `note card`.
fn format_note_card(block: &Block, target: SpaceId, titles: LinkNames<'_>) -> String {
    let last = block.card_title().map(str::to_owned);
    let name = match titles {
        LinkNames::Text => last,
        LinkNames::Hiding(hidden) => match hidden(target) {
            Some(_) => return "note card".to_owned(),
            None => last,
        },
        LinkNames::Titles(titles) => titles(target).or(last),
        LinkNames::Paths(paths) => match paths(target) {
            Some((_, path)) if !path.is_empty() => Some(path),
            _ => return "note card".to_owned(),
        },
    };
    // A title that holds a bracket or a bar keeps it behind a backslash,
    // which an import reads back.
    match name.filter(|name| !name.trim().is_empty() && !name.contains('\n')) {
        Some(name) => format!(
            "[[{}]]",
            crate::markdown_import::escape_note_title(name.trim())
        ),
        None => "note card".to_owned(),
    }
}

/// Alt text as a Markdown image's brackets hold it, its brackets and
/// backslashes escaped.
fn escape_alt(alt: &str) -> String {
    let mut out = String::with_capacity(alt.len());
    for c in alt.chars() {
        if matches!(c, '\\' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The name an image is exported under, adding it to `assets` the first time
/// it is named.
fn image_file_name<'a, E>(
    hash: ImageHash,
    image_names: &mut HashMap<ImageHash, String>,
    assets: &mut Vec<Asset>,
    ext_of: &mut impl FnMut(ImageHash) -> E,
) -> String
where
    E: Into<Option<&'a str>>,
{
    if let Some(existing) = image_names.get(&hash) {
        return existing.clone();
    }
    let raw_ext = ext_of(hash).into().unwrap_or("png");
    let ext = raw_ext.trim_start_matches('.');
    let ext = if ext.is_empty() { "png" } else { ext };
    let hex = hash.to_hex();
    let name = format!("image-{}.{ext}", &hex[..12]);
    image_names.insert(hash, name.clone());
    assets.push(Asset {
        file_name: name.clone(),
        source: AssetSource::ImageHash(hash),
    });
    name
}

fn prefixed(prefix: &str, body: &str) -> String {
    if body.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix} {body}")
    }
}

/// `> [!type] Title`, with `-` after the type when it is folded, then a
/// `> ` line for each body line.
fn format_callout(callout: Callout, text: &str, marks: &Marks, titles: LinkNames<'_>) -> String {
    let (title, body) = callout_parts(text);
    let fold = if callout.folded { "-" } else { "" };
    // The title isn't at a line start: `> [!note] 1. First` stays.
    let title = format_inline_at(text, marks, title, false, titles);
    let mut out = prefixed(&format!("> [!{}]{fold}", callout.type_name()), &title);
    // A body line starts a line, so `#`, `-`, `1.`, or a fence there is
    // escaped as a paragraph's is, and reads back as the same text.
    for line in body.into_iter().flat_map(|body| line_ranges(text, body)) {
        out.push('\n');
        out.push_str(&prefixed(">", &format_inline(text, marks, line, titles)));
    }
    out
}

/// A table's text and marks as a GFM table, as a copy of it gives another
/// app, with note links written as their text.
pub(crate) fn table_markdown(table: Table, text: &str, marks: &Marks) -> String {
    format_table(table, text, marks, LinkNames::Text)
}

/// A GFM table: a header row, the row of dashes with each column's
/// alignment, then the other rows. A table with no header writes an empty
/// one, which reads back as no header. A `|` in a cell is escaped.
fn format_table(table: Table, text: &str, marks: &Marks, titles: LinkNames<'_>) -> String {
    let rows = crate::table_cells(text);
    let line = |cells: Vec<String>| {
        let cells: Vec<String> = cells
            .iter()
            .map(|cell| match cell.is_empty() {
                true => " ".to_owned(),
                false => format!(" {cell} "),
            })
            .collect();
        format!("|{}|", cells.join("|"))
    };
    let cell = |range: Range<u32>| {
        // A cell isn't at a line start: `| 1. One |` stays.
        format_inline_at(text, marks, range, false, titles).replace('|', "\\|")
    };
    let cols = table
        .cols()
        .max(rows.iter().map(Vec::len).max().unwrap_or(1));
    let padded = |row: &Vec<Range<u32>>| {
        let mut cells: Vec<String> = row.iter().cloned().map(cell).collect();
        cells.resize(cols, String::new());
        cells
    };
    let mut out = vec![];
    let mut body = rows.iter();
    match table.header {
        true => out.push(line(body.next().map(padded).unwrap_or_default())),
        false => out.push(line(vec![String::new(); cols])),
    }
    let dashes = (0..cols)
        .map(|col| match table.align(col) {
            ColAlign::None => "---",
            ColAlign::Left => ":---",
            ColAlign::Center => ":---:",
            ColAlign::Right => "---:",
        })
        .map(str::to_owned)
        .collect();
    out.push(line(dashes));
    out.extend(body.map(|row| line(padded(row))));
    out.join("\n")
}

fn format_card(text: &str, marks: &Marks, style: Style<'_>) -> String {
    let (cards, titles) = (style.cards, style.titles);
    // A cloze card has no answer side: its text is the card, so it goes out
    // in the `?? ` form the importer reads back as one card.
    if crate::cloze::has_clozes(text) {
        let mut lines = line_ranges(text, 0..text.len() as u32);
        let first = lines.next().map_or_else(String::new, |range| {
            format_inline_at(text, marks, range, false, titles)
        });
        let mut out = prefixed("??", &first);
        for range in lines {
            out.push('\n');
            out.push_str(&format_inline(text, marks, range, titles));
        }
        return out;
    }
    let parts = CardParts::of(text);
    let question = format_inline(text, marks, parts.question, titles);
    let answer_range = parts.answer.unwrap_or(0..0);
    let answer: Vec<String> = line_ranges(text, answer_range.clone())
        .map(|range| format_inline(text, marks, range, titles))
        .collect();
    if cards == Cards::Shorthand && shorthand_reads_back(&answer) {
        let mut out = prefixed("??", &question);
        for line in answer.iter().filter(|line| !line.is_empty()) {
            out.push('\n');
            out.push_str(line);
        }
        return out;
    }
    let mut out = prefixed("**Q:**", &question);
    let mut lines = line_ranges(text, answer_range);
    let first_answer = lines.next().map_or_else(String::new, |range| {
        format_inline(text, marks, range, titles)
    });
    out.push('\n');
    out.push_str(&prefixed("**A:**", &first_answer));
    for range in lines {
        out.push('\n');
        out.push_str(&format_inline(text, marks, range, titles));
    }
    out
}

/// Whether a Q&A card's answer lines, under `?? question`, read back as
/// that answer: none blank between others, and none the importer would
/// take for an answer label or the start of another block.
fn shorthand_reads_back(answer: &[String]) -> bool {
    let kept = answer
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(0, |last| last + 1);
    answer[..kept].iter().all(|line| {
        let line = line.trim_start();
        !line.is_empty()
            && !["A:", "**A:**", "**Q:**", "??", "#", "```", "~~~"]
                .iter()
                .any(|start| line.starts_with(start))
    })
}

fn line_ranges(text: &str, range: Range<u32>) -> impl Iterator<Item = Range<u32>> + '_ {
    let slice = &text[range.start as usize..range.end as usize];
    let mut start = range.start;
    slice.split('\n').map(move |line| {
        let len = line.len() as u32;
        let line_range = start..start + len;
        start += len + 1;
        line_range
    })
}

fn format_inline(text: &str, marks: &Marks, slice: Range<u32>, titles: LinkNames<'_>) -> String {
    format_inline_at(text, marks, slice, true, titles)
}

/// Inline Markdown for `slice`, each web link in it as `[text](url)` and
/// each note link as `[[text]]`, or `[[Title|text]]` when `titles` gives
/// its note a title other than its text;
/// `line_start` says whether it begins a line, where `#`, `-`, or `1.`
/// would start a block and so are escaped.
fn format_inline_at(
    text: &str,
    marks: &Marks,
    slice: Range<u32>,
    line_start: bool,
    titles: LinkNames<'_>,
) -> String {
    let mut out = String::new();
    let mut at = slice.start;
    let links = marks
        .links()
        .iter()
        .filter(|link| link.start < slice.end && slice.start < link.end);
    for link in links {
        let (start, end) = (link.start.max(slice.start), link.end.min(slice.end));
        // White space at a link's edges goes outside its brackets, where
        // Markdown keeps it, and a link of only white space is plain text.
        let words = &text[start as usize..end as usize];
        let start = start + (words.len() - words.trim_start().len()) as u32;
        let end = end - (words.len() - words.trim_end().len()) as u32;
        if start >= end {
            continue;
        }
        // A note link is `[[its text]]`, which is the note's title unless
        // someone changed it. Text that can't sit between `[[` and `]]`
        // stays plain.
        let words = &text[start as usize..end as usize];
        // A link to a note the caller may not see shows no link, and not
        // that note's title: its own words when someone wrote others.
        let private = match (link.target.note(), titles) {
            (Some(note), LinkNames::Paths(paths)) => paths(note)
                .filter(|(_, path)| path.is_empty())
                .map(|(title, _)| title),
            (Some(note), LinkNames::Hiding(hidden)) => hidden(note),
            _ => None,
        };
        if let Some(title) = private {
            if at < start {
                let line_start = line_start && at == slice.start;
                out.push_str(&format_marks(text, marks, at..start, line_start));
            }
            match title.trim() == words.trim() {
                true => out.push_str(PRIVATE_LINK),
                false => out.push_str(&format_marks(text, marks, start..end, false)),
            }
            at = end;
            continue;
        }
        let wiki = link.target.note().is_some()
            && !words.contains(['[', ']', '|', '\n'])
            && !words.starts_with(' ');
        if link.target.web().is_none() && !wiki {
            continue;
        }
        if at < start {
            let line_start = line_start && at == slice.start;
            out.push_str(&format_marks(text, marks, at..start, line_start));
        }
        match link.target.web() {
            Some(url) => {
                out.push('[');
                out.push_str(&format_marks(text, marks, start..end, false));
                out.push_str("](");
                out.push_str(&link_destination(url.as_str()));
                out.push(')');
            }
            None => {
                out.push_str("[[");
                let title = match (link.target.note(), titles) {
                    (Some(note), LinkNames::Titles(titles)) => titles(note),
                    (Some(note), LinkNames::Paths(paths)) => paths(note)
                        .filter(|(title, _)| title != words)
                        .map(|(_, path)| path),
                    _ => None,
                };
                if let Some(title) =
                    title.filter(|title| title != words && !title.contains(['[', ']', '|', '\n']))
                {
                    out.push_str(&title);
                    out.push('|');
                }
                out.push_str(words);
                out.push_str("]]");
            }
        }
        at = end;
        // `[[Title]](...)` reads back as a web link's text, so a `(` just
        // after a note link is escaped, unless a link of its own holds it.
        let held = marks.links().iter().any(|l| l.start <= end && end < l.end);
        if wiki && end < slice.end && text[end as usize..].starts_with('(') && !held {
            out.push_str("\\(");
            at = end + 1;
        }
    }
    if at < slice.end {
        let line_start = line_start && at == slice.start;
        out.push_str(&format_marks(text, marks, at..slice.end, line_start));
    }
    out
}

/// A link's address as a Markdown destination: in `<` and `>` when a
/// bracket in it could end the link early, its backslashes escaped.
fn link_destination(url: &str) -> String {
    let escaped = url.replace('\\', "\\\\");
    match url.contains(['(', ')']) {
        true => format!("<{escaped}>"),
        false => escaped,
    }
}

/// Inline Markdown for the marks of `slice`, with no link.
fn format_marks(text: &str, marks: &Marks, slice: Range<u32>, line_start: bool) -> String {
    let runs: Vec<(Range<u32>, MarkSet)> = marks
        .runs()
        .filter_map(|(r, set)| {
            let start = r.start.max(slice.start);
            let end = r.end.min(slice.end);
            (start < end).then_some((start..end, set))
        })
        .collect();
    if runs.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    let mut stack: Vec<Mark> = Vec::new();

    for (ix, (range, set)) in runs.iter().enumerate() {
        if let Some(first_missing) = stack.iter().position(|m| !set.contains(*m)) {
            while stack.len() > first_missing {
                let popped = stack.pop().unwrap();
                out.push_str(mark_delim(popped));
            }
        }

        // The mark that runs longest opens first, so it closes last and
        // the others nest inside it; of two that end together, the order
        // here.
        let mut to_open: Vec<Mark> = [Mark::Bold, Mark::Italic, Mark::Strike, Mark::Highlight]
            .into_iter()
            .filter(|m| set.contains(*m) && !stack.contains(m))
            .collect();
        to_open.sort_by_key(|m| std::cmp::Reverse(active_until(&runs, ix, *m)));
        for mark in to_open {
            out.push_str(mark_delim(mark));
            stack.push(mark);
        }

        let run_text = &text[range.start as usize..range.end as usize];
        if set.contains(Mark::Code) {
            out.push_str(&format_code_span(run_text));
        } else {
            let at_line_start = line_start && ix == 0 && stack.is_empty();
            escape_plain(run_text, at_line_start, &mut out);
        }
    }

    while let Some(mark) = stack.pop() {
        out.push_str(mark_delim(mark));
    }

    out
}

fn mark_delim(mark: Mark) -> &'static str {
    match mark {
        Mark::Bold => "**",
        Mark::Italic => "*",
        Mark::Highlight => "==",
        Mark::Strike => "~~",
        Mark::Code => unreachable!("code is formatted per run"),
    }
}

fn active_until(runs: &[(Range<u32>, MarkSet)], from: usize, mark: Mark) -> u32 {
    let mut end = runs[from].0.start;
    for (range, set) in &runs[from..] {
        if set.contains(mark) {
            end = range.end;
        } else {
            break;
        }
    }
    end
}

fn format_code_span(text: &str) -> String {
    let fence = "`".repeat(longest_backtick_run(text) + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for b in text.bytes() {
        if b == b'`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

fn escape_plain(text: &str, at_line_start: bool, out: &mut String) {
    let trigger_byte = if at_line_start {
        line_start_trigger_byte(text)
    } else {
        None
    };
    for (byte_ix, ch) in text.char_indices() {
        // `==` would read back as a highlight, so an `=` beside another, or
        // at either end of the run where a mark's `==` may sit, is escaped.
        let paired = ch == '='
            && (text[..byte_ix].chars().next_back().is_none_or(|c| c == '=')
                || text[byte_ix + 1..].chars().next().is_none_or(|c| c == '='));
        if Some(byte_ix) == trigger_byte
            || paired
            || matches!(ch, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '~')
        {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn line_start_trigger_byte(text: &str) -> Option<usize> {
    let trimmed = text.trim_start_matches([' ', '\t']);
    let ws_len = text.len() - trimmed.len();
    let first = trimmed.chars().next()?;
    if matches!(first, '#' | '-' | '+' | '=') {
        return Some(ws_len);
    }
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len > 0 {
        let rest = &trimmed[digits_len..];
        if rest.starts_with('.') || rest.starts_with(')') {
            let after = &rest[1..];
            if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
                return Some(ws_len + digits_len);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::SpaceId;
    use crate::image::{Image, ImageFit, ImageWidth, PixelSize};
    use crate::marks::MarkSpan;
    use crate::order::OrderKey;
    use crate::space::{Lifecycle, Title};
    use crate::time::Timestamp;
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    fn space() -> SpaceId {
        SpaceId::from_bytes(&[1; 16]).unwrap()
    }

    fn id(n: u8) -> BlockId {
        BlockId::from_bytes(&[n; 16]).unwrap()
    }

    fn bx(n: u8) -> BoxId {
        BoxId::from_bytes(&[0x40 + n; 16]).unwrap()
    }

    fn span(mark: Mark, start: u32, end: u32) -> MarkSpan {
        MarkSpan { start, end, mark }
    }

    fn block_with_marks(
        n: u8,
        textbox: Option<BoxId>,
        kind: BlockKind,
        text: &str,
        spans: &[MarkSpan],
    ) -> Block {
        let marks = if kind.is_image() {
            Marks::default()
        } else {
            Marks::from_spans(text, spans).unwrap()
        };
        Block::from_stored(
            id(n),
            space(),
            textbox,
            OrderKey::from_bytes(vec![n]).unwrap(),
            kind,
            text.to_owned(),
            marks,
            None,
        )
        .unwrap()
    }

    fn block(n: u8, kind: BlockKind, text: &str) -> Block {
        block_with_marks(n, None, kind, text, &[])
    }

    fn image_of(byte: u8) -> Image {
        Image {
            hash: ImageHash::from_bytes([byte; 32]),
            size: PixelSize {
                width: NonZeroU32::new(640).unwrap(),
                height: NonZeroU32::new(480).unwrap(),
            },
        }
    }

    fn pages_image_kind(byte: u8) -> BlockKind {
        BlockKind::Image {
            image: image_of(byte),
            fit: ImageFit::Own(ImageWidth::from_stored(320).unwrap()),
        }
    }

    #[test]
    fn every_block_kind_formats_to_its_markdown_form() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, BlockKind::Heading(HeadingLevel::One), "Heading 1"),
                block(2, BlockKind::Heading(HeadingLevel::Two), "Heading 2"),
                block(3, BlockKind::Heading(HeadingLevel::Three), "Heading 3"),
                block(4, BlockKind::Paragraph, "A plain paragraph."),
                block(5, BlockKind::Bulleted, "First bullet"),
                block(6, BlockKind::Numbered, "First numbered"),
                block(7, BlockKind::Check { done: false }, "Open task"),
                block(8, BlockKind::Check { done: true }, "Done task"),
                block(
                    9,
                    BlockKind::Code(CodeLang::Rust),
                    "fn main() {}\nlet x = 1;",
                ),
                block(10, BlockKind::Code(CodeLang::Plain), "plain text code"),
                block(11, BlockKind::Card, "What is Flumen?\nA notes app."),
                block(12, pages_image_kind(0x1a), ""),
            ],
            vec![],
        )
        .unwrap();

        let (md, assets) = markdown(&doc, "My Space", vec![], |_| "png");

        let expected = "\
# Heading 1

## Heading 2

### Heading 3

A plain paragraph.

- First bullet

1. First numbered

- [ ] Open task
- [x] Done task

```rust
fn main() {}
let x = 1;
```

```
plain text code
```

**Q:** What is Flumen?
**A:** A notes app.

![](<My Space files/image-1a1a1a1a1a1a.png>)
";
        assert_eq!(md, expected);
        assert_eq!(
            assets,
            vec![Asset {
                file_name: "image-1a1a1a1a1a1a.png".to_owned(),
                source: AssetSource::ImageHash(image_of(0x1a).hash),
            }]
        );
    }

    #[test]
    fn highlight_and_strike_go_out_and_come_back() {
        let text = "Keep this and drop that, a == b";
        let b1 = block_with_marks(
            1,
            None,
            BlockKind::Paragraph,
            text,
            &[
                span(Mark::Highlight, 5, 9),
                span(Mark::Strike, 14, 23),
                span(Mark::Bold, 19, 23),
            ],
        );
        let doc = Document::pages(space(), vec![b1], vec![]).unwrap();
        let (md, _) = markdown(&doc, "Notes", vec![], |_| "png");
        assert_eq!(md, "Keep ==this== and ~~drop **that**~~, a \\=\\= b\n");
        let parsed = crate::markdown_import::parse_markdown(&md);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].text, text);
        assert_eq!(parsed[0].marks, doc.get(0).unwrap().marks().clone());
    }

    #[test]
    fn a_divider_first_in_the_file_cant_read_back_as_front_matter() {
        let blocks = vec![
            block(1, BlockKind::Divider, ""),
            block(2, BlockKind::Paragraph, "title: not yaml"),
            block(3, BlockKind::Divider, ""),
        ];
        let doc = Document::pages(space(), blocks, vec![]).unwrap();
        let (md, _) = markdown(&doc, "Notes", vec![], |_| "png");
        assert_eq!(md, "***\n\ntitle: not yaml\n\n---\n");
        let kinds: Vec<BlockKind> = crate::markdown_import::parse_markdown(&md)
            .iter()
            .map(|parsed| parsed.kind)
            .collect();
        assert_eq!(
            kinds,
            [BlockKind::Divider, BlockKind::Paragraph, BlockKind::Divider]
        );
    }

    #[test]
    fn inline_marks_support_nested_overlapping_and_adjacent_runs() {
        let b1 = block_with_marks(
            1,
            None,
            BlockKind::Paragraph,
            "hello brave world",
            &[span(Mark::Bold, 0, 17), span(Mark::Italic, 6, 11)],
        );
        let b2 = block_with_marks(
            2,
            None,
            BlockKind::Paragraph,
            "hello brave world",
            &[span(Mark::Italic, 0, 17), span(Mark::Bold, 6, 11)],
        );
        let b3 = block_with_marks(
            3,
            None,
            BlockKind::Paragraph,
            "hello world",
            &[span(Mark::Bold, 0, 11), span(Mark::Italic, 0, 5)],
        );
        let b4 = block_with_marks(
            4,
            None,
            BlockKind::Paragraph,
            "hello world",
            &[span(Mark::Italic, 0, 11), span(Mark::Bold, 0, 5)],
        );
        let b5 = block_with_marks(
            5,
            None,
            BlockKind::Paragraph,
            "foobarbaz",
            &[
                span(Mark::Bold, 0, 3),
                span(Mark::Italic, 3, 6),
                span(Mark::Code, 6, 9),
            ],
        );
        let b6 = block_with_marks(
            6,
            None,
            BlockKind::Paragraph,
            "run fn() now",
            &[span(Mark::Bold, 0, 12), span(Mark::Code, 4, 8)],
        );

        let doc = Document::pages(space(), vec![b1, b2, b3, b4, b5, b6], vec![]).unwrap();
        let (md, _) = markdown(&doc, "Notes", vec![], |_| "png");

        let expected = "\
**hello *brave* world**

*hello **brave** world*

***hello* world**

***hello** world*

**foo***bar*`baz`

**run `fn()` now**
";
        assert_eq!(md, expected);
    }

    #[test]
    fn plain_text_escapes_markdown_specials_and_line_start_triggers() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, BlockKind::Paragraph, "a *b* _c_ `d` [e](f) <g> ~h~ \\i"),
                block(2, BlockKind::Paragraph, "# not a heading"),
                block(3, BlockKind::Paragraph, "- not a bullet"),
                block(4, BlockKind::Paragraph, "+ not a bullet"),
                block(5, BlockKind::Paragraph, "=== not a setext underline"),
                block(6, BlockKind::Paragraph, "1. not a numbered list"),
                block(7, BlockKind::Paragraph, "12) not a numbered list"),
                block(8, BlockKind::Paragraph, "3.14 in C# and C++ is fine"),
            ],
            vec![],
        )
        .unwrap();

        let (md, _) = markdown(&doc, "Notes", vec![], |_| "png");
        let expected = "\
a \\*b\\* \\_c\\_ \\`d\\` \\[e\\](f) \\<g\\> \\~h\\~ \\\\i

\\# not a heading

\\- not a bullet

\\+ not a bullet

\\=\\=\\= not a setext underline

1\\. not a numbered list

12\\) not a numbered list

3.14 in C# and C++ is fine
";
        assert_eq!(md, expected);
    }

    #[test]
    fn backticks_inside_fenced_and_inline_code_widen_the_fence() {
        let inline = block_with_marks(
            1,
            None,
            BlockKind::Paragraph,
            "use a`b or ``x`` or `edge`",
            &[
                span(Mark::Code, 4, 7),
                span(Mark::Code, 11, 16),
                span(Mark::Code, 20, 26),
            ],
        );
        let code_three = block(
            2,
            BlockKind::Code(CodeLang::JavaScript),
            "const s = ```hello```;",
        );
        let code_four = block(3, BlockKind::Code(CodeLang::Plain), "````\nraw\n````");

        let doc = Document::pages(space(), vec![inline, code_three, code_four], vec![]).unwrap();
        let (md, _) = markdown(&doc, "Notes", vec![], |_| "png");

        let expected = "\
use ``a`b`` or ``` ``x`` ``` or `` `edge` ``

````js
const s = ```hello```;
````

`````
````
raw
````
`````
";
        assert_eq!(md, expected);
    }

    #[test]
    fn numbered_lists_count_from_one_and_reset_after_other_blocks() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, BlockKind::Numbered, "first"),
                block(2, BlockKind::Numbered, "second"),
                block(3, BlockKind::Numbered, "third"),
                block(4, BlockKind::Paragraph, "interruption"),
                block(5, BlockKind::Numbered, "restarted one"),
                block(6, BlockKind::Numbered, "restarted two"),
            ],
            vec![],
        )
        .unwrap();

        let (md, _) = markdown(&doc, "Notes", vec![], |_| "png");
        let expected = "\
1. first
2. second
3. third

interruption

1. restarted one
2. restarted two
";
        assert_eq!(md, expected);
    }

    #[test]
    fn consecutive_items_of_same_list_kind_group_without_blank_lines() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, BlockKind::Bulleted, "b1"),
                block(2, BlockKind::Bulleted, "b2"),
                block(3, BlockKind::Check { done: false }, "c1"),
                block(4, BlockKind::Check { done: true }, "c2"),
                block(5, BlockKind::Numbered, "n1"),
                block(6, BlockKind::Numbered, "n2"),
                block(7, BlockKind::Bulleted, "b3"),
            ],
            vec![],
        )
        .unwrap();

        let (md, _) = markdown(&doc, "Notes", vec![], |_| "png");
        let expected = "\
- b1
- b2

- [ ] c1
- [x] c2

1. n1
2. n2

- b3
";
        assert_eq!(md, expected);
        // The AI apps' form keeps bullets and checklist items together, as
        // an agent writes them, and a numbered list apart.
        let (md, _) = markdown_with(&doc, "Notes", vec![], |_| "png", Cards::Shorthand);
        assert_eq!(
            md,
            "- b1\n- b2\n- [ ] c1\n- [x] c2\n\n1. n1\n2. n2\n\n- b3\n"
        );
    }

    #[test]
    fn cards_format_multiline_and_empty_answers() {
        let multi = block_with_marks(
            1,
            None,
            BlockKind::Card,
            "What are the steps?\nFirst step\nSecond step\nThird step",
            &[span(Mark::Bold, 13, 18), span(Mark::Italic, 20, 25)],
        );
        let empty_with_newline = block(2, BlockKind::Card, "Unanswered question?\n");
        let empty_without_newline = block(3, BlockKind::Card, "Draft question?");

        let doc = Document::pages(
            space(),
            vec![multi, empty_with_newline, empty_without_newline],
            vec![],
        )
        .unwrap();
        let (md, _) = markdown(&doc, "Cards", vec![], |_| "png");

        let expected = "\
**Q:** What are the **steps**?
**A:** *First* step
Second step
Third step

**Q:** Unanswered question?
**A:**

**Q:** Draft question?
**A:**
";
        assert_eq!(md, expected);
    }

    #[test]
    fn shorthand_cards_read_back_as_the_same_cards() {
        let multi = block_with_marks(
            1,
            None,
            BlockKind::Card,
            "What are the steps?\nFirst step\nSecond step",
            &[span(Mark::Bold, 13, 18)],
        );
        let empty = block(2, BlockKind::Card, "Draft question?");
        // An answer line the importer would take for a label stays labelled.
        let labelled = block(3, BlockKind::Card, "Which prefix?\nA: the answer label");
        let doc = Document::pages(space(), vec![multi, empty, labelled], vec![]).unwrap();
        let (md, _) = markdown_with(&doc, "Cards", vec![], |_| "png", Cards::Shorthand);
        assert_eq!(
            md,
            "\
?? What are the **steps**?
First step
Second step

?? Draft question?

**Q:** Which prefix?
**A:** A: the answer label
"
        );
        let parsed = crate::markdown_import::parse_markdown(&md);
        let texts: Vec<&str> = parsed.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "What are the steps?\nFirst step\nSecond step",
                "Draft question?",
                "Which prefix?\nA: the answer label",
            ]
        );
        assert!(parsed.iter().all(|b| b.kind == BlockKind::Card));
        // The app's own export keeps its labels.
        let (exported, _) = markdown(&doc, "Cards", vec![], |_| "png");
        assert!(exported.starts_with("**Q:** What are the **steps**?\n**A:** First step"));
    }

    #[test]
    fn cloze_cards_export_as_one_card_and_come_back_the_same() {
        let cloze = block_with_marks(
            1,
            None,
            BlockKind::Card,
            "The capital of {{c1::France}} is {{c2::Paris}}\nIt sits on the Seine",
            &[span(Mark::Bold, 4, 11)],
        );
        let qa = block(2, BlockKind::Card, "What is Flumen?\nA notes app.");
        let doc = Document::pages(space(), vec![cloze, qa], vec![]).unwrap();
        let (md, _) = markdown(&doc, "Cards", vec![], |_| "png");
        assert_eq!(
            md,
            "\
?? The **capital** of {{c1::France}} is {{c2::Paris}}
It sits on the Seine

**Q:** What is Flumen?
**A:** A notes app.
"
        );
        let parsed = crate::markdown_import::parse_markdown(&md);
        let texts: Vec<(&BlockKind, &str)> =
            parsed.iter().map(|b| (&b.kind, b.text.as_str())).collect();
        assert_eq!(
            texts,
            [
                (
                    &BlockKind::Card,
                    "The capital of {{c1::France}} is {{c2::Paris}}\nIt sits on the Seine"
                ),
                (&BlockKind::Card, "What is Flumen?\nA notes app."),
            ]
        );
    }

    #[test]
    fn images_are_deduplicated_by_hash_in_document_order() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, pages_image_kind(0xaa), ""),
                block(2, pages_image_kind(0xbb), ""),
                block(3, pages_image_kind(0xaa), ""),
            ],
            vec![],
        )
        .unwrap();

        let hash_a = image_of(0xaa).hash;
        let hash_b = image_of(0xbb).hash;
        let (md, assets) = markdown(&doc, "Gallery", vec![], |h| {
            if h == hash_b { "jpg" } else { "png" }
        });

        let expected = "\
![](<Gallery files/image-aaaaaaaaaaaa.png>)

![](<Gallery files/image-bbbbbbbbbbbb.jpg>)

![](<Gallery files/image-aaaaaaaaaaaa.png>)
";
        assert_eq!(md, expected);
        assert_eq!(
            assets,
            vec![
                Asset {
                    file_name: "image-aaaaaaaaaaaa.png".to_owned(),
                    source: AssetSource::ImageHash(hash_a),
                },
                Asset {
                    file_name: "image-bbbbbbbbbbbb.jpg".to_owned(),
                    source: AssetSource::ImageHash(hash_b),
                },
            ],
            "only one Asset per unique ImageHash, in first-seen order"
        );
    }

    #[test]
    fn every_asset_an_export_writes_has_an_asset_name_and_other_names_do_not() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, BlockKind::Paragraph, "Text"),
                block(2, pages_image_kind(0xaa), ""),
                block(3, pages_image_kind(0xbb), ""),
            ],
            vec![],
        )
        .unwrap();
        let drawings = (0..12)
            .map(|n| Drawing {
                after: Some(id(1)),
                png: vec![n],
            })
            .collect();
        let hash_b = image_of(0xbb).hash;
        let (_, assets) = markdown(&doc, "Mixed", drawings, |h| {
            if h == hash_b { "webp" } else { "jpg" }
        });
        assert_eq!(assets.len(), 14);
        for asset in &assets {
            assert!(is_asset_name(&asset.file_name), "{}", asset.file_name);
        }

        for other in [
            "notes.txt",
            "drawing-final.png",
            "drawing-.png",
            "drawing-01.png",
            "drawing-1.jpg",
            "drawing-1.png.bak",
            "image-aaaaaaaaaaaa.txt",
            "image-AAAAAAAAAAAA.png",
            "image-aaaaaaaaaaa.png",
            "image-aaaaaaaaaaaaa.png",
            "photo.png",
        ] {
            assert!(!is_asset_name(other), "{other}");
        }
    }

    #[test]
    fn drawings_place_after_their_block_and_at_the_end_in_document_order() {
        let doc = Document::pages(
            space(),
            vec![
                block(1, BlockKind::Paragraph, "First block"),
                block(2, BlockKind::Paragraph, "Second block"),
            ],
            vec![],
        )
        .unwrap();

        let drawings = vec![
            Drawing {
                after: None,
                png: vec![3],
            },
            Drawing {
                after: Some(id(2)),
                png: vec![2],
            },
            Drawing {
                after: Some(id(1)),
                png: vec![1],
            },
        ];

        let (md, assets) = markdown(&doc, "Sketch", drawings, |_| "png");
        let expected = "\
First block

![](<Sketch files/drawing-1.png>)

Second block

![](<Sketch files/drawing-2.png>)

![](<Sketch files/drawing-3.png>)
";
        assert_eq!(md, expected);
        assert_eq!(
            assets,
            vec![
                Asset {
                    file_name: "drawing-1.png".to_owned(),
                    source: AssetSource::Bytes(vec![1]),
                },
                Asset {
                    file_name: "drawing-2.png".to_owned(),
                    source: AssetSource::Bytes(vec![2]),
                },
                Asset {
                    file_name: "drawing-3.png".to_owned(),
                    source: AssetSource::Bytes(vec![3]),
                },
            ]
        );
    }

    #[test]
    fn canvas_exports_boxes_in_reading_order_top_then_left_then_canvas_drawing() {
        // Box 1 has the earliest block order and lowest BoxId, but sits near the bottom.
        let box_bottom = TextBox::from_stored(bx(1), space(), [50.0, 400.0], 320.0, 0).unwrap();
        // Box 2 sits at the top-right.
        let box_top_right = TextBox::from_stored(bx(2), space(), [500.0, 80.0], 320.0, 1).unwrap();
        // Box 3 sits at the top-left (same top y=80.0, smaller x=120.0).
        let box_top_left = TextBox::from_stored(bx(3), space(), [120.0, 80.0], 320.0, 2).unwrap();

        let blocks = vec![
            block_with_marks(1, Some(bx(1)), BlockKind::Paragraph, "Bottom box", &[]),
            block_with_marks(2, Some(bx(2)), BlockKind::Bulleted, "Top-right 1", &[]),
            block_with_marks(3, Some(bx(2)), BlockKind::Bulleted, "Top-right 2", &[]),
            block_with_marks(
                4,
                Some(bx(3)),
                BlockKind::Heading(HeadingLevel::One),
                "Top-left",
                &[],
            ),
            block_with_marks(5, Some(bx(3)), BlockKind::Paragraph, "Under top-left", &[]),
        ];

        let doc = Document::canvas(
            space(),
            None,
            vec![box_bottom, box_top_right, box_top_left],
            blocks,
            vec![],
        )
        .unwrap();

        let (md, assets) = markdown(
            &doc,
            "Board",
            vec![Drawing {
                after: None,
                png: vec![42],
            }],
            |_| "png",
        );

        let expected = "\
# Top-left

Under top-left

- Top-right 1
- Top-right 2

Bottom box

![](<Board files/drawing-1.png>)
";
        assert_eq!(md, expected);
        assert_eq!(
            assets,
            vec![Asset {
                file_name: "drawing-1.png".to_owned(),
                source: AssetSource::Bytes(vec![42]),
            }]
        );
    }

    #[test]
    fn a_device_name_gets_a_mark_so_it_names_a_file() {
        for (raw, stem) in [
            ("Nul", "Nul_"),
            ("con", "con_"),
            ("AUX.notes", "AUX_.notes"),
            ("prn .md", "prn_.md"),
            ("COM1", "COM1_"),
            ("lpt9", "lpt9_"),
            ("COM0", "COM0_"),
            ("Com\u{b9}", "Com\u{b9}_"),
            ("LPT\u{b3}.x", "LPT\u{b3}_.x"),
            ("nul. . ", "nul_"),
            // Names that only start like one stay as they are.
            ("Console", "Console"),
            ("COM10", "COM10"),
            ("nul x", "nul x"),
            ("LPT", "LPT"),
            ("my.nul", "my.nul"),
        ] {
            assert_eq!(sanitize_file_stem(raw), stem, "{raw:?}");
        }
    }

    #[test]
    fn space_file_names_handle_inbox_untitled_trashed_and_forbidden_chars() {
        let t = Timestamp::from_millis;
        let inbox = Space::from_stored(
            SpaceId::INBOX,
            Layout::Pages,
            None,
            Lifecycle::Active,
            t(0),
            t(0),
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(file_stem(&inbox), "Inbox");
        assert_eq!(file_name(&inbox), "Inbox.md");

        let untitled = Space::from_stored(
            space(),
            Layout::Pages,
            None,
            Lifecycle::Active,
            t(0),
            t(0),
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(file_stem(&untitled), "Untitled");
        assert_eq!(file_name(&untitled), "Untitled.md");

        let forbidden = Space::from_stored(
            space(),
            Layout::Pages,
            Title::parse("Q3: Plan / <Draft>? \"v1\" * | \\ end."),
            Lifecycle::Trashed { at: t(10) },
            t(0),
            t(10),
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(file_stem(&forbidden), "Q3 Plan  Draft v1    end");
        assert_eq!(file_name(&forbidden), "Q3 Plan  Draft v1    end.md");

        let only_forbidden = Space::from_stored(
            space(),
            Layout::Pages,
            Title::parse("???...***:::"),
            Lifecycle::Active,
            t(0),
            t(0),
            None,
            false,
            BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(file_stem(&only_forbidden), "Untitled");
    }

    #[test]
    fn sniff_ext_recognizes_all_five_image_headers() {
        assert_eq!(sniff_ext(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(sniff_ext(b"\xff\xd8\xff\xe0rest"), Some("jpg"));
        assert_eq!(sniff_ext(b"GIF87arest"), Some("gif"));
        assert_eq!(sniff_ext(b"GIF89arest"), Some("gif"));
        assert_eq!(sniff_ext(b"RIFF\x00\x00\x00\x00WEBPVP8 "), Some("webp"));
        assert_eq!(sniff_ext(b"BM123456"), Some("bmp"));
        assert_eq!(sniff_ext(b"not an image"), None);
        assert_eq!(sniff_ext(b""), None);
    }
}
