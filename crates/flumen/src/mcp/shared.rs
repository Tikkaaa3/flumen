//! The notes Connect copies into AI apps (`Preferences/Index`, the
//! Preferences topics, `Skills/`, and each project's `Index`), as one
//! [`Shared`]: each note's place, title, and whole text, so a tool call's
//! change to them can be told in its reply, shown in Flumen, and undone.

use std::collections::BTreeMap;

use flumen_model::SpaceId;

/// The longest line diff worked out line by line; a longer one shows the
/// changed middle as removed, then added.
const DIFF_CELLS_MAX: usize = 4_000_000;

/// Where a note Connect copies sits, which decides what it becomes in the
/// apps.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Place {
    /// The home Index is consulted directly, never copied to an AI client.
    Layout,
    /// `Preferences/Index`: its lines are the Always lines.
    Always,
    /// Another page directly in `Preferences/`.
    Topic,
    /// The `Index` of a skill folder, by the folder's name: its SKILL.md.
    SkillIndex(String),
    /// Another page of a skill folder: one of its rulebooks.
    SkillNote(String),
    /// The `Index` of a project, by the project's path, as
    /// `Projects/Flumen`: the project's rules in `context` and the
    /// instructions.
    ProjectIndex(String),
}

impl Place {
    /// The folder it sits in, as `Preferences` or `Skills/deploy`.
    pub fn folder(&self) -> String {
        match self {
            Place::Layout => String::new(),
            Place::Always | Place::Topic => flumen_model::PREFERENCES_FOLDER.to_owned(),
            Place::SkillIndex(folder) | Place::SkillNote(folder) => {
                format!("{}/{folder}", flumen_model::SKILLS_FOLDER)
            }
            Place::ProjectIndex(path) => path.clone(),
        }
    }
}

/// What a copied note holds.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Body {
    /// A Preferences note: every one of its lines, and its Markdown, each
    /// as AI apps read it. The apps get its first lines, and read the rest
    /// in the note, so the whole note counts.
    Lines {
        lines: Vec<String>,
        markdown: String,
    },
    /// A skill page's, or a project `Index`'s, Markdown, as AI apps read
    /// it.
    Markdown(String),
    /// It gives the apps nothing Flumen can copy (a canvas, say). Connect
    /// copies nothing of it.
    Unknown,
    /// Its document wasn't in memory, so what it holds is unknown. Connect
    /// copies nothing of it until it loads: a link a rename
    /// in an AI call rewrote reaches it only then.
    NotLoaded,
}

impl Body {
    /// Its text as AI apps read it, when Flumen knows it.
    pub fn text(&self) -> Option<&str> {
        match self {
            Body::Lines { markdown, .. } | Body::Markdown(markdown) => Some(markdown),
            Body::Unknown | Body::NotLoaded => None,
        }
    }
}

/// One note as Connect copies it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub place: Place,
    pub title: String,
    pub body: Body,
    /// The note's own Markdown, a link to a note AI apps can't see kept as
    /// it is, so a change to such a link is a change too. `None` when
    /// Flumen doesn't know it.
    pub own: Option<String>,
    /// The home its Preferences and Skills are in, spelled as its folder
    /// is (`AI`, or the person's `ai`), or `""` for the top level
    /// (`Library::ai_home_path`).
    pub home: String,
}

impl Entry {
    /// Its path as AI apps name it, as `AI/Skills/deploy/Index`.
    pub fn path(&self) -> String {
        match (&self.place, self.home.as_str()) {
            (Place::Layout, "") => self.title.clone(),
            (Place::Layout, home) => format!("{home}/{}", self.title),
            (Place::ProjectIndex(_), _) | (_, "") => {
                format!("{}/{}", self.place.folder(), self.title)
            }
            (_, home) => format!("{home}/{}/{}", self.place.folder(), self.title),
        }
    }
}

/// What Connect copies, by note.
pub type Shared = BTreeMap<SpaceId, Entry>;

/// One line of a diff between a note before and after a change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Same,
    Removed,
    Added,
}

/// A note's text before a change against after it, line by line.
pub fn line_diff(before: &str, after: &str) -> Vec<(Side, String)> {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let mut out: Vec<(Side, String)> = old[..head]
        .iter()
        .map(|l| (Side::Same, (*l).to_owned()))
        .collect();
    if a.len().saturating_mul(b.len()) > DIFF_CELLS_MAX {
        out.extend(a.iter().map(|l| (Side::Removed, (*l).to_owned())));
        out.extend(b.iter().map(|l| (Side::Added, (*l).to_owned())));
    } else {
        // The longest run both share, from the end, then walked forward.
        let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                lcs[i][j] = match a[i] == b[j] {
                    true => lcs[i + 1][j + 1] + 1,
                    false => lcs[i + 1][j].max(lcs[i][j + 1]),
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                out.push((Side::Same, a[i].to_owned()));
                i += 1;
                j += 1;
            } else if j < b.len() && (i == a.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
                out.push((Side::Added, b[j].to_owned()));
                j += 1;
            } else {
                out.push((Side::Removed, a[i].to_owned()));
                i += 1;
            }
        }
    }
    out.extend(
        old[old.len() - tail..]
            .iter()
            .map(|l| (Side::Same, (*l).to_owned())),
    );
    out
}
