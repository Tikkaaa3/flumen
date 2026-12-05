//! `view`: a picture of a note space as drawn, or of one image in a note.

use base64::Engine as _;
use flumen_model::Layout;
use gpui::WindowTextSystem;
use serde_json::{Value, json};

use super::{Call, Host, Reply, note_ref, open_note, require_read, str_arg, text};
use crate::editor::{CanvasBackground, canvas_png_fit, card_shows};
use crate::mcp::images as note_images;

/// The longest side a note space is drawn at.
const MAX_RENDER_SIDE: u32 = 4096;

pub(super) async fn view<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_read(&call.settings)?;
    let scope = &call.scope;
    let note = open_note(host, call, "note", str_arg(args, "note").unwrap_or("")).await?;
    let max_side = args
        .get("max_side")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    if let Some(raw) = str_arg(args, "image") {
        if args.get("background").is_some() {
            return Err("background: only a note space takes one; leave it out with image".into());
        }
        return view_image(host, call, note, raw, args, max_side).await;
    }
    if args.get("crop").is_some() {
        return Err("crop: it cuts one image; give image too, or leave crop out".into());
    }
    let background = match str_arg(args, "background").unwrap_or("light") {
        "dark" => CanvasBackground::Dark,
        "transparent" => CanvasBackground::Transparent,
        _ => CanvasBackground::Light,
    };
    let max_side = max_side
        .unwrap_or(note_images::SEND_SIDE)
        .clamp(64, MAX_RENDER_SIDE);
    let images = host.images()?;
    let text_system = host.text_system();
    let (doc, named, cards) = host.lib(|lib| {
        if !lib.ai_visible(note, scope) {
            return Err(super::gone());
        }
        let meta = lib.space(note).ok_or_else(super::gone)?;
        match meta.layout() {
            Layout::Canvas => {}
            Layout::Pages => {
                return Err(
                    "note: this note is a page, so there is no drawing to see; read it, or give image to see one of its images"
                        .to_owned(),
                );
            }
            Layout::Pdf => {
                return Err("note: a PDF can't be drawn here; search finds its pages".to_owned());
            }
        }
        let real = lib
            .document(note)
            .ok_or_else(|| "note: it couldn't be read; try again".to_owned())?;
        // The picture names no note this agent can't see.
        let hidden = |id| lib.ai_hidden_title(id, scope);
        let doc = real.hiding_links(&hidden).unwrap_or_else(|| real.clone());
        let cards = picture_cards(lib, &doc, scope);
        Ok((doc, note_ref(lib, scope, note), cards))
    })?;
    let drawn = host
        .offload(move || {
            let wts = WindowTextSystem::new(text_system);
            canvas_png_fit(
                &doc,
                &wts,
                background,
                &cards,
                |hash| images.read(hash).ok(),
                max_side,
            )
        })
        .await?;
    let [x, y, width, height] = drawn.bounds;
    // Enough to map a pixel back to the canvas: canvas = x + pixel / scale.
    let mut about = named;
    about["width_px"] = json!(drawn.pixels[0]);
    about["height_px"] = json!(drawn.pixels[1]);
    about["scale"] = json!((f64::from(drawn.scale) * 1000.0).round() / 1000.0);
    about["canvas_bounds"] = json!({
        "x": x.round() as i64, "y": y.round() as i64,
        "width": width.round() as i64, "height": height.round() as i64,
    });
    let mut out = vec![json!({
        "type": "image",
        "data": base64::engine::general_purpose::STANDARD.encode(&drawn.png),
        "mimeType": "image/png"
    })];
    out.extend(text(about));
    Ok(out)
}

/// What each note card in `doc` shows in a picture an agent asks for: only
/// a note `scope` sees. A card to any other note reads "Note card" in the
/// picture and nothing more.
pub(super) fn picture_cards(
    lib: &crate::shell::AppLibrary,
    doc: &flumen_model::Document,
    scope: &flumen_model::AiScope,
) -> crate::editor::CardsShown {
    card_shows(lib, doc, |target| lib.ai_visible(target, scope))
}

/// One image of a note, by its box id, block id, or hash: the picture,
/// upright, cut to `crop` when given.
async fn view_image<H: Host>(
    host: &mut H,
    call: &Call,
    note: flumen_model::SpaceId,
    raw: &str,
    args: &Value,
    max_side: Option<u32>,
) -> Reply {
    let crop = match args.get("crop") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let side = |key: &str| {
                value
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| format!("crop.{key}: give a whole number of pixels"))
            };
            Some([side("x")?, side("y")?, side("width")?, side("height")?])
        }
    };
    let max_side = max_side
        .unwrap_or(note_images::SEND_SIDE)
        .clamp(64, note_images::MAX_SEND_SIDE);
    let store = host.images()?;
    let raw = raw.to_owned();
    let (found, mut meta) = host.lib(|lib| {
        if !lib.ai_visible(note, &call.scope) {
            return Err(super::gone());
        }
        let doc = lib
            .document(note)
            .ok_or_else(|| "note: it couldn't be read; try again".to_owned())?;
        let found = note_images::find_image(doc, &raw).map_err(|why| format!("image: {why}"))?;
        let meta = note_images::image_meta(&store, doc, &found);
        Ok((found, meta))
    })?;
    let hash = found.image.hash;
    let sent = host
        .offload(move || {
            let bytes = store
                .read(hash)
                .map_err(|_| "image: its file is missing from Flumen's image folder".to_owned())?;
            note_images::picture(&bytes, crop, max_side)
        })
        .await?;
    meta["sent_width"] = json!(sent.size[0]);
    meta["sent_height"] = json!(sent.size[1]);
    if let Some([x, y, w, h]) = sent.crop {
        meta["crop"] = json!({ "x": x, "y": y, "width": w, "height": h });
        if crop != sent.crop {
            meta["clamped"] = json!(true);
        }
    }
    let mut out = vec![note_images::image_content(&sent)];
    out.extend(text(meta));
    Ok(out)
}
