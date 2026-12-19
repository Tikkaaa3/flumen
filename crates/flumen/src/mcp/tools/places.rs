//! Where things go, as setup writes it in the `## Places` section of the
//! home's `Index`, and a project's own `Index` may override: the folders,
//! the pages at the top of a project, and how decisions are named. The
//! folder values are paths inside the home (`Library::ai_home`): `Projects`
//! is `AI/Projects`, and a value that starts with `/` is from the top level.
//! The task tools (`note`, `log`, `decide`, `tick`) and `context` read it,
//! so an agent never has to work it out.

use flumen_model::{AiHome, AiScope, BlockKind, Document, FolderId, PathError, link_title};
use serde_json::{Map, Value, json};

use super::{Call, Host};
use crate::shell::AppLibrary;

/// The heading of the section, matched ignoring case.
const SECTION: &str = "places";
/// The most digits a decision number takes, so it fits a `u64`.
const DIGITS_MAX: usize = 9;

/// Where quick notes go.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Quick {
    /// Scratch notes at the top level, tagged `scratch`.
    Scratch,
    /// Notes in this folder path.
    Folder(String),
}

/// The folder quick notes go to in the home `AI`, when no line names one.
pub(super) const QUICK_NOTES: &str = "Quick notes";

/// How decision pages are named, from an example of the first one such as
/// `D-0001 Title`: what comes before the number, how many digits it is
/// padded to, the first number, and what comes between it and the title.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Naming {
    pub prefix: String,
    pub width: usize,
    pub first: u64,
    pub separator: String,
}

impl Default for Naming {
    fn default() -> Naming {
        Naming {
            prefix: String::new(),
            width: 4,
            first: 1,
            separator: " ".into(),
        }
    }
}

impl Naming {
    /// The naming an example like `D-0001 Title`, `ADR-001 - Title`, or
    /// `D1 Title` shows. `None` when it holds no number.
    pub fn from_example(example: &str) -> Option<Naming> {
        let example = example.trim().trim_end_matches('.');
        // `Decisions/D-0001 Title` names the folder too.
        let example = example.rsplit('/').next().unwrap_or(example).trim_start();
        let start = example.find(|c: char| c.is_ascii_digit())?;
        let digits: String = example[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if digits.len() > DIGITS_MAX {
            return None;
        }
        let after = &example[start + digits.len()..];
        let separator: String = after.chars().take_while(|c| !c.is_alphanumeric()).collect();
        Some(Naming {
            prefix: example[..start].to_owned(),
            width: digits.len(),
            first: digits.parse().ok()?,
            separator: match separator.is_empty() {
                true => " ".into(),
                false => separator,
            },
        })
    }

    /// The number of a page titled `title`, when the title fits this
    /// naming: the prefix (ignoring case), then the number, at least as
    /// wide as the naming's, then the end or something that isn't a letter
    /// or digit.
    pub fn number_of(&self, title: &str) -> Option<u64> {
        let title = title.trim();
        let head = title.get(..self.prefix.len())?;
        if !head.eq_ignore_ascii_case(&self.prefix) {
            return None;
        }
        let rest = &title[self.prefix.len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || digits.len() > DIGITS_MAX || digits.len() < self.width {
            return None;
        }
        let fits = rest[digits.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        fits.then(|| digits.parse().ok()).flatten()
    }

    /// The number as a title starts with it: `D-0004`.
    pub fn label(&self, number: u64) -> String {
        format!("{}{number:0width$}", self.prefix, width = self.width)
    }

    /// The whole title of decision `number`: `D-0004 Store versions in
    /// SQLite`.
    pub fn title(&self, number: u64, title: &str) -> String {
        format!("{}{}{}", self.label(number), self.separator, title.trim())
    }

    /// Whether `title` already starts with a decision number in this
    /// naming: its prefix (ignoring case), then digits, then the end or
    /// something that isn't a letter or digit, as `D-12: …` for
    /// `D-0001 Title`. With no prefix the digits are at least as many as
    /// the naming's, as `0003 …`. Anything else, such as `UTF-8 only
    /// input` or `Use v2 of the API`, is a title to number.
    pub fn carries_number(&self, title: &str) -> bool {
        let title = title.trim();
        let Some(head) = title.get(..self.prefix.len()) else {
            return false;
        };
        if !head.eq_ignore_ascii_case(&self.prefix) {
            return false;
        }
        let rest = &title[self.prefix.len()..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let least = match self.prefix.is_empty() {
            true => self.width.max(1),
            false => 1,
        };
        let ends = rest[digits..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        (least..=DIGITS_MAX).contains(&digits) && ends
    }
}

/// Every place, by name: what setup's `## Places` section says, with the
/// defaults for each line it doesn't have.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Places {
    pub projects: String,
    pub topics: String,
    pub quick: Quick,
    pub roadmap: String,
    pub log: String,
    pub plans: String,
    pub decisions: String,
    pub naming: Naming,
    /// Whether an `Index` gave the naming; when none did, the decision
    /// pages already there show it (`naming_in`).
    pub named: bool,
    pub research: String,
    pub diagrams: String,
}

impl Places {
    /// The places for `home` with no `## Places` lines: quick notes in its
    /// `Quick notes` folder when it is `AI`, scratch notes in the older
    /// top-level layout.
    pub fn for_home(home: AiHome) -> Places {
        Places {
            quick: match home {
                AiHome::Folder(_) => Quick::Folder(QUICK_NOTES.into()),
                AiHome::Top | AiHome::Taken => Quick::Scratch,
            },
            ..Places::default()
        }
    }

    /// The folders a `## Places` line names in the home, as paths from the
    /// top level: `Projects` is `AI/Projects` when the home is `AI`.
    /// The home folder is spelled as it is (`ai`).
    pub fn in_home(mut self, lib: &AppLibrary, home: AiHome) -> Places {
        self.projects = lib.ai_home_join(home, &self.projects);
        self.topics = lib.ai_home_join(home, &self.topics);
        if let Quick::Folder(folder) = &self.quick {
            self.quick = Quick::Folder(lib.ai_home_join(home, folder));
        }
        self
    }
}

impl Default for Places {
    fn default() -> Places {
        Places {
            projects: "Projects".into(),
            topics: "Topics".into(),
            quick: Quick::Scratch,
            roadmap: "Roadmap".into(),
            log: "Log".into(),
            plans: "Plans".into(),
            decisions: "Decisions".into(),
            naming: Naming::default(),
            named: false,
            research: "Research".into(),
            diagrams: "Diagrams".into(),
        }
    }
}

/// Which lines a source may set.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lines {
    /// Every line.
    All,
    /// Only the ones inside a project: the pages at its top, its folders,
    /// and the decisions' naming.
    InProject,
}

impl Places {
    /// Takes the lines of a `## Places` section, each `Name: value`, over
    /// what is set. Names match ignoring case; an unknown name, a line
    /// without a colon, and an empty value change nothing.
    pub fn apply(&mut self, lines: &[String], which: Lines) {
        for line in lines {
            let line = line.trim();
            let line = ["- ", "* ", "+ "]
                .iter()
                .find_map(|mark| line.strip_prefix(mark))
                .unwrap_or(line);
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim().to_lowercase();
            let value = value.trim().trim_end_matches('.').trim();
            if value.is_empty() {
                continue;
            }
            let folder = folder_value(value);
            let top = which == Lines::All;
            match name.as_str() {
                "projects" if top => set(&mut self.projects, folder),
                "topics" if top => set(&mut self.topics, folder),
                "quick notes" if top => {
                    self.quick = match value.to_lowercase().contains("scratch") {
                        true => Quick::Scratch,
                        false => match folder {
                            Some(folder) => Quick::Folder(folder),
                            None => continue,
                        },
                    };
                }
                "in a project" => self.pages_at_top(value),
                "roadmap" => set(&mut self.roadmap, folder),
                "log" => set(&mut self.log, folder),
                "plans" => set(&mut self.plans, folder),
                "research" => set(&mut self.research, folder),
                "diagrams" => set(&mut self.diagrams, folder),
                "decisions" => self.decisions_line(value),
                _ => {}
            }
        }
    }

    /// `Index, Roadmap, Architecture, Log`: the pages at the top of a
    /// project. Each is found by its usual name; when the user renamed
    /// them and all four are there, by their place in the list.
    fn pages_at_top(&mut self, value: &str) {
        let pages: Vec<&str> = value
            .split(',')
            .map(str::trim)
            .filter(|page| !page.is_empty())
            .collect();
        let named = |name: &str| pages.iter().any(|page| page.eq_ignore_ascii_case(name));
        if !named("roadmap")
            && !named("log")
            && let [_, roadmap, _, log] = pages.as_slice()
        {
            set(&mut self.roadmap, folder_value(roadmap));
            set(&mut self.log, folder_value(log));
        }
    }

    /// `Decisions, named D-0001 Title`: the folder, and an example of the
    /// first decision's title.
    fn decisions_line(&mut self, value: &str) {
        let lower = value.to_ascii_lowercase();
        let named = lower.match_indices("named").find(|(at, _)| {
            lower[..*at]
                .chars()
                .next_back()
                .is_none_or(|c| c == ' ' || c == ',')
        });
        let (folder, example) = match named {
            Some((at, word)) => (&value[..at], Some(&value[at + word.len()..])),
            None => (value, None),
        };
        set(
            &mut self.decisions,
            folder_value(folder.trim().trim_end_matches(',')),
        );
        if let Some(naming) = example.and_then(Naming::from_example) {
            self.naming = naming;
            self.named = true;
        }
    }
}

fn set(slot: &mut String, value: Option<String>) {
    if let Some(value) = value {
        *slot = value;
    }
}

/// A folder or page name as a line gives it: its parts trimmed, with no
/// empty part. `None` when nothing is left.
fn folder_value(value: &str) -> Option<String> {
    let parts: Vec<&str> = value
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The lines of an `Index` page's `## Places` section, as their text: the
/// blocks after the first heading named `Places` up to the next heading.
pub(super) fn section_lines(doc: &Document) -> Vec<String> {
    let mut lines = vec![];
    let mut inside = false;
    for (block, _) in doc.iter() {
        if matches!(block.kind(), BlockKind::Heading(_)) {
            if inside {
                break;
            }
            inside = block.text().trim().eq_ignore_ascii_case(SECTION);
            continue;
        }
        if inside && !block.kind().is_image() {
            lines.extend(block.text().lines().map(str::to_owned));
        }
    }
    lines
}

/// The places for a call in `project` (or none): the home's `Index`, then
/// the project's, over the defaults, with the folders as paths from the
/// top level. Loads the notes first: the top-level `Index` too, since its
/// text says whether it is the home's.
pub(super) async fn places<H: Host>(
    host: &mut H,
    call: &Call,
    project: Option<FolderId>,
) -> Places {
    let scope = &call.scope;
    let reads = call.settings.notes_access.can_read();
    if !reads {
        return host.lib(|lib| {
            let home = lib.ai_home(scope);
            Places::for_home(home).in_home(lib, home)
        });
    }
    let top = host.lib(|lib| lib.ai_folder_index(None, scope));
    if let Some(top) = top
        && host.lib(|lib| lib.needs_document(top))
    {
        let _ = host.load(top).await;
    }
    let (home, notes): (AiHome, [Option<_>; 2]) = host.lib(|lib| {
        let home = lib.ai_home(scope);
        (
            home,
            [
                lib.ai_home_index(home, scope),
                project.and_then(|p| lib.ai_folder_index(Some(p), scope)),
            ],
        )
    });
    for note in notes.iter().flatten() {
        if host.lib(|lib| lib.needs_document(*note)) {
            let _ = host.load(*note).await;
        }
    }
    host.lib(|lib| {
        let mut places = Places::for_home(home);
        let lines = |id: Option<_>| -> Vec<String> {
            id.and_then(|id| lib.document(id))
                .map(section_lines)
                .unwrap_or_default()
        };
        places.apply(&lines(notes[0]), Lines::All);
        if let Some(w) = &call.workspace {
            w.apply(&mut places)
        }
        // A project's own lines win, for what is inside it.
        places.apply(&lines(notes[1]), Lines::InProject);
        places.in_home(lib, home)
    })
}

/// The top-level folders the `## Places` lines of the older layout's
/// `Index` name for projects and topics, and `Preferences` and `Skills`:
/// what the move into the home folder takes. Load the top-level `Index`
/// first.
pub(crate) fn home_move_names(lib: &AppLibrary, tag: &str) -> Vec<String> {
    let scope = AiScope::new(tag.to_owned());
    let mut places = Places::default();
    if let Some(doc) = lib
        .ai_folder_index(None, &scope)
        .and_then(|id| lib.document(id))
    {
        places.apply(&section_lines(doc), Lines::All);
    }
    let mut names = vec![
        flumen_model::PREFERENCES_FOLDER.to_owned(),
        flumen_model::SKILLS_FOLDER.to_owned(),
    ];
    for path in [&places.projects, &places.topics] {
        let path = path.trim_start_matches('/');
        // Only a top-level folder moves; one inside another stays.
        if !path.contains('/') && !names.iter().any(|n| n.eq_ignore_ascii_case(path)) {
            names.push(path.to_owned());
        }
    }
    names
}

/// The project a task tool works in: `project` when the call gives it (a
/// folder path, or a name in the projects folder), else the connection's.
pub(super) fn project_folder(
    lib: &AppLibrary,
    call: &Call,
    projects: &str,
    raw: Option<&str>,
) -> Result<FolderId, String> {
    let scope = &call.scope;
    let Some(raw) = raw.map(str::trim) else {
        return lib.ai_project(scope).ok_or_else(|| {
            let example = match call.client.via {
                "command" => "project=\"Projects/Orbit\"",
                _ => "\"project\": \"Projects/Orbit\"",
            };
            format!(
                "project: no project folder is named after the folder this app works in; give project, as in {example}, added to this call"
            )
        });
    };
    let top_level =
        || "project: give a project folder, like \"Projects/Orbit\", not the top level".to_owned();
    // A project that isn't there may be this repo's under another name (its
    // crate's, say): the error names the one of the app's working folder.
    let missing = |err: PathError| match lib.ai_project(scope) {
        Some(own) => format!(
            "project: {err}; the project of the folder this app works in is \"{}\", which calls use when project is left out",
            lib.folder_path(own)
        ),
        None => format!("project: {err}"),
    };
    match lib.ai_resolve_folder(raw, scope) {
        Ok(Some(id)) => Ok(id),
        Ok(None) => Err(top_level()),
        // A bare name is looked for in the projects folder too, then as a
        // project folder anywhere, as `Projects/Flumen` outside the AI
        // folder.
        Err(_) if !raw.contains('/') => {
            match lib.ai_resolve_folder(&format!("{projects}/{raw}"), scope) {
                Ok(Some(id)) => Ok(id),
                Ok(None) => Err(top_level()),
                Err(err) => lib.project_for_cwd(raw, scope).ok_or_else(|| missing(err)),
            }
        }
        Err(err) => Err(missing(err)),
    }
}

/// The places and the project a task tool works in, or why there is none.
pub(super) async fn project_places<H: Host>(
    host: &mut H,
    call: &Call,
    raw: Option<&str>,
) -> Result<(FolderId, String, Places), String> {
    let root = places(host, call, None).await;
    let project = host.lib(|lib| project_folder(lib, call, &root.projects, raw))?;
    let places = places(host, call, Some(project)).await;
    let path = host.lib(|lib| lib.folder_path(project));
    Ok((project, path, places))
}

/// The number the next decision in `folder` gets: one more than the
/// highest among the visible pages there whose titles fit the naming, or
/// the naming's first, past any number a private page there (in the Trash
/// too) has taken already, so no two decisions share one. A skipped number
/// says nothing of why.
pub(super) fn next_decision(
    lib: &AppLibrary,
    scope: &AiScope,
    folder: Option<FolderId>,
    naming: &Naming,
) -> u64 {
    let Some(folder) = folder else {
        return naming.first;
    };
    let mut next = titles_in(lib, scope, folder)
        .iter()
        .filter_map(|title| naming.number_of(title))
        .max()
        .map_or(naming.first, |n| n.saturating_add(1));
    let taken: std::collections::HashSet<u64> = lib
        .active()
        .chain(lib.trashed())
        .filter(|note| lib.space_folder(note.id()) == Some(folder))
        .filter_map(|note| naming.number_of(&link_title(note)))
        .collect();
    while taken.contains(&next) && next < u64::MAX {
        next += 1;
    }
    next
}

/// The titles of the visible pages in `folder`.
fn titles_in(lib: &AppLibrary, scope: &AiScope, folder: FolderId) -> Vec<String> {
    lib.ai_visible_notes(scope)
        .into_iter()
        .filter(|note| lib.space_folder(note.id()) == Some(folder))
        .map(link_title)
        .collect()
}

/// How the decisions in `folder` are named: as an `Index` the call read
/// says; when none says, as most of the decision pages already there are,
/// so their numbers go on; else the default.
pub(super) fn naming_in(
    lib: &AppLibrary,
    scope: &AiScope,
    folder: Option<FolderId>,
    places: &Places,
) -> Naming {
    if places.named {
        return places.naming.clone();
    }
    folder
        .and_then(|folder| Naming::from_titles(&titles_in(lib, scope, folder)))
        .unwrap_or_else(|| places.naming.clone())
}

impl Naming {
    /// The naming most of `titles` share, counting only titles that start
    /// like a decision number: up to five letters and a dash or not, then
    /// the number (three digits or more when nothing comes before it).
    /// Between as many, the one with the highest number.
    pub fn from_titles(titles: &[String]) -> Option<Naming> {
        // Each naming, how many titles fit it, and their highest number.
        let mut seen: Vec<(Naming, usize, u64)> = vec![];
        for title in titles {
            let Some(mut naming) = Naming::from_example(title) else {
                continue;
            };
            let letters = naming.prefix.trim_end_matches(['-', '_']);
            let dashes = naming.prefix.len() - letters.len();
            let usual = letters.len() <= 5
                && letters.chars().all(|c| c.is_ascii_alphabetic())
                && dashes <= 1
                && (!naming.prefix.is_empty() || naming.width >= 3);
            let Some(number) = naming.number_of(title).filter(|_| usual) else {
                continue;
            };
            naming.first = 1;
            let key = |n: &Naming| (n.prefix.to_ascii_lowercase(), n.width, n.separator.clone());
            match seen.iter_mut().find(|(each, ..)| key(each) == key(&naming)) {
                // The latest one's letters, as the user writes them now.
                Some((each, count, top)) => {
                    *count += 1;
                    if number > *top {
                        (*each, *top) = (naming, number);
                    }
                }
                None => seen.push((naming, 1, number)),
            }
        }
        seen.into_iter()
            .max_by_key(|(_, count, top)| (*count, *top))
            .map(|(naming, ..)| naming)
    }
}

/// `context`'s `places` and `next_decision`: full paths, the project's
/// when there is one.
pub(super) fn context_places(
    lib: &AppLibrary,
    call: &Call,
    project: Option<FolderId>,
    places: &Places,
) -> Map<String, Value> {
    let scope = &call.scope;
    let mut out = Map::new();
    let quick = match &places.quick {
        Quick::Scratch => "scratch notes at the top level".into(),
        Quick::Folder(folder) => folder.clone(),
    };
    let mut paths = Map::new();
    for (key, value) in [("projects", &places.projects), ("topics", &places.topics)] {
        paths.insert(key.into(), json!(value));
    }
    if let Some(project) = project {
        let base = lib.folder_path(project);
        for (key, value) in [
            ("plans", &places.plans),
            ("decisions", &places.decisions),
            ("research", &places.research),
            ("diagrams", &places.diagrams),
            ("roadmap", &places.roadmap),
            ("log", &places.log),
        ] {
            paths.insert(key.into(), json!(call.destination(&base, value)));
        }
        let decisions = lib
            .ai_resolve_folder(&call.destination(&base, &places.decisions), scope)
            .ok()
            .flatten();
        let naming = naming_in(lib, scope, decisions, places);
        let next = next_decision(lib, scope, decisions, &naming);
        out.insert("next_decision".into(), json!(naming.label(next)));
    }
    paths.insert("quick".into(), json!(quick));
    out.insert("places".into(), Value::Object(paths));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    const SETUP: &str = "- Projects: Projects\n- Topics: Topics\n- Archive: Archive\n- Quick notes: scratch\n- In a project: Index, Roadmap, Architecture, Log\n- Plans: Plans\n- Decisions: Decisions, named D-0001 Title\n- Research: Research\n- Diagrams: Diagrams";

    #[test]
    fn no_section_gives_the_defaults_and_setups_section_reads_back() {
        let mut places = Places::default();
        places.apply(&[], Lines::All);
        assert_eq!(places, Places::default());
        assert_eq!(places.naming.title(3, "Keep SQLite"), "0003 Keep SQLite");
        places.apply(&lines(SETUP), Lines::All);
        assert_eq!(
            places,
            Places {
                naming: Naming {
                    prefix: "D-".into(),
                    ..Naming::default()
                },
                named: true,
                ..Places::default()
            }
        );
    }

    #[test]
    fn every_naming_example_gives_its_prefix_digits_and_separator() {
        for (example, prefix, width, separator, title) in [
            ("D-0001 Title", "D-", 4, " ", "D-0004 Use SQLite"),
            ("0001 Title", "", 4, " ", "0004 Use SQLite"),
            ("ADR-001 Title", "ADR-", 3, " ", "ADR-004 Use SQLite"),
            ("D1 Title", "D", 1, " ", "D4 Use SQLite"),
            ("ADR-001 - Title", "ADR-", 3, " - ", "ADR-004 - Use SQLite"),
            (
                "Decisions/D-0001: Title.",
                "D-",
                4,
                ": ",
                "D-0004: Use SQLite",
            ),
        ] {
            let naming = Naming::from_example(example).unwrap();
            assert_eq!(
                (
                    naming.prefix.as_str(),
                    naming.width,
                    naming.separator.as_str()
                ),
                (prefix, width, separator),
                "{example}"
            );
            assert_eq!(naming.first, 1, "{example}");
            assert_eq!(naming.title(4, " Use SQLite "), title, "{example}");
        }
        assert_eq!(Naming::from_example("Title"), None);
        assert_eq!(Naming::from_example("D-1234567890 Title"), None);
    }

    #[test]
    fn numbers_are_read_only_from_titles_that_fit() {
        let d = Naming::from_example("D-0001 Title").unwrap();
        assert_eq!(d.number_of("D-0007 Keep it"), Some(7));
        assert_eq!(d.number_of("d-0012"), Some(12));
        assert_eq!(d.number_of("D-12345 Wide"), Some(12345));
        for title in [
            "0007 Old style",
            "D-07 Short",
            "Design notes",
            "D-0007x",
            "Index",
        ] {
            assert_eq!(d.number_of(title), None, "{title}");
        }
        let short = Naming::from_example("D1 Title").unwrap();
        assert_eq!(short.number_of("D12 Twelve"), Some(12));
        assert_eq!(short.number_of("Design"), None);
        assert_eq!(short.number_of("D-1 Dashed"), None);
        let bare = Naming::default();
        assert_eq!(bare.number_of("0003 Store versions"), Some(3));
        assert_eq!(bare.number_of("D-0003 Store versions"), None);
        assert_eq!(bare.number_of("3D printing"), None);
    }

    #[test]
    fn a_title_with_its_own_number_is_noticed() {
        let d = Naming::from_example("D-0001 Title").unwrap();
        for title in ["D-0004 Use SQLite", "d-12: Use SQLite", "D-7"] {
            assert!(d.carries_number(title), "{title}");
        }
        // Only the naming `## Places` gives counts: a digit-dash or a
        // version in the words is part of the title.
        let words = [
            "Use SQLite",
            "3D printing",
            "Q3 plan",
            "SQLite 3 over files",
            "Phase 2",
            "UTF-8 only input",
            "Use v2 of the API",
            "Version 3 rollout",
            "ADR-1 Use SQLite",
            "0004 Use SQLite",
            "D-Day plan",
        ];
        for title in words {
            assert!(!d.carries_number(title), "{title}");
        }
        let bare = Naming::default();
        assert!(bare.carries_number("0004 Use SQLite"));
        for title in [
            "UTF-8 only input",
            "Use v2 of the API",
            "Version 3 rollout",
            "100 users",
        ] {
            assert!(!bare.carries_number(title), "{title}");
        }
    }

    #[test]
    fn a_renamed_folder_a_folder_for_quick_notes_and_renamed_pages() {
        let mut places = Places::default();
        places.apply(
            &lines(
                "- topics: Notes\n- QUICK NOTES: Inbox/Quick\n- Archive: AI / Archive /\n- In a project: Index, Plan, Design, Journal\n- Decisions: ADR",
            ),
            Lines::All,
        );
        assert_eq!(places.topics, "Notes");
        // An `Archive` line from an Index setup wrote before M31c changes
        // nothing.
        assert_eq!(places.quick, Quick::Folder("Inbox/Quick".into()));
        assert_eq!(
            (places.roadmap.as_str(), places.log.as_str()),
            ("Plan", "Journal")
        );
        assert_eq!(places.decisions, "ADR");
        assert_eq!(places.naming, Naming::default());
        // Named pages are found by name, wherever they are in the list.
        let mut named = Places::default();
        named.apply(&lines("- In a project: Index, Log, Roadmap"), Lines::All);
        assert_eq!(
            (named.roadmap.as_str(), named.log.as_str()),
            ("Roadmap", "Log")
        );
    }

    #[test]
    fn junk_lines_change_nothing() {
        let mut places = Places::default();
        places.apply(
            &lines(
                "Plain words with no colon\n- Colour: blue\n- Plans:\n- : Plans\n- Plans: /\n- Decisions: Decisions, named Title\n- Unnamed: x\n\n",
            ),
            Lines::All,
        );
        assert_eq!(places, Places::default());
    }

    #[test]
    fn a_project_line_wins_and_inside_a_project_only_its_own_lines_count() {
        let mut places = Places::default();
        places.apply(&lines(SETUP), Lines::All);
        places.apply(
            &lines(
                "- Decisions: Choices, named ADR-001 Title\n- Topics: Elsewhere\n- Log: Changes",
            ),
            Lines::InProject,
        );
        assert_eq!(places.decisions, "Choices");
        assert_eq!(places.naming.label(2), "ADR-002");
        assert_eq!(places.log, "Changes");
        assert_eq!(
            places.topics, "Topics",
            "a project can't move the top level"
        );
    }
}
