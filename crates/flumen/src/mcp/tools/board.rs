//! `board`: makes and renames the board's columns and labels, and gives
//! a label its colour. `tasks` with `view: "board"` reads them. Nothing
//! here removes a column or a label: the user does that in Flumen.

use serde_json::{Value, json};

use super::tasks::{color_named, column_for, column_named, label_named, labels_listed, names};
use super::{Call, Host, Reply, require_tasks, str_arg, text};
use crate::shell::AppLibrary;

/// The names a call gives in `field`: a list, or one name, or several split
/// at commas (as the flumen command sends `column=Waiting,Blocked`) when no
/// column or label (`taken`) has the whole text as its name.
fn names_arg<'a>(args: &'a Value, field: &str, taken: impl Fn(&str) -> bool) -> Vec<&'a str> {
    match args.get(field) {
        Some(Value::String(name)) if name.contains(',') && !taken(name) => name
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect(),
        Some(Value::String(name)) => vec![name.as_str()],
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    }
}

fn columns_listed(lib: &AppLibrary) -> Vec<String> {
    lib.board_columns()
        .iter()
        .map(|column| column.title().to_owned())
        .collect()
}

pub(super) fn board<H: Host>(host: &mut H, call: &Call, args: &Value) -> Reply {
    require_tasks(&call.settings)?;
    let columns = host.lib(|lib| names_arg(args, "column", |name| column_named(lib, name).is_ok()));
    let labels = host.lib(|lib| names_arg(args, "label", |name| label_named(lib, name).is_some()));
    let rename = str_arg(args, "rename");
    let color = str_arg(args, "color")
        .map(|raw| color_named("color", raw))
        .transpose()?;
    if columns.is_empty() && labels.is_empty() {
        return Err(
            "nothing to do: give column or label, the names to make; with rename, the one to rename"
                .into(),
        );
    }
    if let Some(blank) = columns
        .iter()
        .chain(&labels)
        .find(|name| name.trim().is_empty())
    {
        return Err(format!(
            "{blank:?}: a name is empty; give each column or label a name"
        ));
    }
    if color.is_some() && labels.is_empty() {
        return Err("color: only a label has one; give label too".into());
    }
    if let Some(new) = rename {
        if new.trim().is_empty() {
            return Err("rename: it is empty; give the new name".into());
        }
        if columns.len() + labels.len() != 1 {
            return Err(
                "rename: name one column or one label to rename; nothing was changed".into(),
            );
        }
    }
    let now = host.now();
    let out = host.lib_mut(|lib| -> Result<Value, String> {
        let mut made: Vec<String> = vec![];
        let mut changed: Vec<String> = vec![];
        // Everything is checked before anything changes.
        if let Some(new) = rename {
            let new = new.trim();
            if let Some(old) = columns.first() {
                let id = column_named(lib, old)?;
                let taken = column_named(lib, new).is_ok_and(|other| other != id);
                if taken {
                    return Err(format!(
                        "rename: the board has a column {new:?} already; nothing was changed"
                    ));
                }
                lib.rename_column(id, new, now);
                changed.push(format!("column {:?} is {new:?}", old.trim()));
            }
            if let Some(old) = labels.first() {
                let id = label_named(lib, old).ok_or_else(|| {
                    format!(
                        "label: no label {old:?}; the board's labels are {}",
                        names(lib.board_labels().iter().map(|l| l.title()))
                    )
                })?;
                if label_named(lib, new).is_some_and(|other| other != id) {
                    return Err(format!(
                        "rename: the board has a label {new:?} already; nothing was changed"
                    ));
                }
                lib.rename_label(id, new, now);
                if let Some(color) = color {
                    lib.set_label_color(id, color, now);
                }
                changed.push(format!("label {:?} is {new:?}", old.trim()));
            }
        } else {
            // A board never shown gets its starting columns first, as the
            // app gives them, so a new column joins them.
            if !columns.is_empty() {
                column_for(lib, None, now)?;
            }
            for name in &columns {
                if column_named(lib, name).is_err() {
                    lib.add_column(name, now)
                        .ok_or_else(|| format!("column: {name:?} can't be a column's name"))?;
                    made.push(format!("column {:?}", name.trim()));
                }
            }
            for name in &labels {
                match label_named(lib, name) {
                    Some(id) => {
                        if let Some(color) = color {
                            lib.set_label_color(id, color, now);
                            changed.push(format!("label {:?} is {}", name.trim(), color.key()));
                        }
                    }
                    None => {
                        lib.add_label(name, color, now)
                            .ok_or_else(|| format!("label: {name:?} can't be a label's name"))?;
                        made.push(format!("label {:?}", name.trim()));
                    }
                }
            }
        }
        let mut out = json!({ "columns": columns_listed(lib), "labels": labels_listed(lib) });
        if !made.is_empty() {
            out["made"] = json!(made);
        }
        if !changed.is_empty() {
            out["changed"] = json!(changed);
        }
        if made.is_empty() && changed.is_empty() {
            out["unchanged"] = json!("the board has them already");
        }
        Ok(out)
    })?;
    Ok(text(out))
}
