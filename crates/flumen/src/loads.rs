//! Loading a Space's document into memory, and verbs that wait for one.
//! `Library` holds a document only once it was opened or needed, so a verb
//! on a Space that wasn't says which document it needs. The page loads it,
//! attaches it, and calls the verb again.

use crate::i18n::tr;
use std::collections::HashMap;
use std::time::Duration;

use flumen_model::{Document, Library, Persist, Space, SpaceId, Timestamp};
use flumen_store::{LoadError, Writer};
use gpui::{App, Context, Entity, EventEmitter, Global, SharedString, Task};

use crate::clock::Clock;
use crate::shell::AppLibrary;

/// Makes every load take this much longer, so a check can act while a
/// document loads.
pub struct SlowLoads(pub Duration);

impl Global for SlowLoads {}

/// Attaches a document the store loaded. `Ok` means `space`'s document is
/// in memory now, so a verb that needed it can't ask for it again and
/// load it forever.
pub fn attach<P: Persist>(
    library: &mut Library<P>,
    space: SpaceId,
    loaded: Result<Document, LoadError>,
    now: Timestamp,
) -> Result<(), String> {
    match loaded {
        Ok(document) => {
            library.attach_document(document, now);
            match library.document(space) {
                Some(_) => Ok(()),
                None => Err(tr("the note loaded but couldn\u{2019}t be opened").into()),
            }
        }
        Err(LoadError::Corrupt { reason }) => Err(reason),
        Err(LoadError::Stopped) => Err(tr("the storage thread stopped").into()),
    }
}

/// Loads `space`'s document and attaches it, or says why it couldn't.
pub fn load(
    store: &Writer,
    library: &Entity<AppLibrary>,
    space: SpaceId,
    cx: &mut App,
) -> Task<Result<(), String>> {
    let loading = library
        .read(cx)
        .space(space)
        .map(Space::layout)
        .map(|layout| store.load_document(space, layout));
    let slow = cx.try_global::<SlowLoads>().map(|slow| slow.0);
    let library = library.clone();
    cx.spawn(async move |cx| {
        let Some(loading) = loading else {
            return Err(tr("the note is gone").into());
        };
        let loaded = loading.await;
        if let Some(slow) = slow {
            cx.background_executor().timer(slow).await;
        }
        cx.update(|cx| {
            let now = Clock::now(cx);
            library.update(cx, |library, cx| {
                cx.notify();
                attach(library, space, loaded, now)
            })
        })
    })
}

/// What calling a verb did.
pub enum Applied {
    Done,
    /// Nothing changed, and loading a document wouldn't help.
    Refused,
    /// Nothing changed, for a reason the person should read.
    Failed(SharedString),
    /// Nothing changed, because this Space's document isn't in memory.
    Needs(SpaceId),
}

/// A verb that may need a document, and can be called again once it loaded.
pub trait Queued: 'static {
    /// Whether `earlier` sets what this sets, so only this one counts.
    fn replaces(&self, earlier: &Self) -> bool;

    fn apply(&self, library: &mut AppLibrary, now: Timestamp) -> Applied;
}

pub enum Settled<V> {
    /// The verb ran, at once or after its document loaded.
    Done(V),
    /// A document couldn't load, or the verb said why it did nothing.
    Failed(SharedString),
}

/// The verbs that wait, under the Space whose load each waits for, in the
/// order they were made. A Space keeps its entry while its document loads,
/// with or without a verb behind it, so one load runs per Space.
struct Waiting<V>(HashMap<SpaceId, Vec<V>>);

impl<V: Queued> Waiting<V> {
    /// Puts `verb` behind `space`'s load, in place of every waiting verb it
    /// replaces, whichever load that one waits for. Says whether the load
    /// has yet to start.
    fn push(&mut self, space: SpaceId, verb: V) -> bool {
        for verbs in self.0.values_mut() {
            verbs.retain(|earlier| !verb.replaces(earlier));
        }
        let starts = !self.0.contains_key(&space);
        self.0.entry(space).or_default().push(verb);
        starts
    }
}

/// Verbs waiting behind one load per Space. A verb made while its document
/// loads waits for the same load, and replaces an earlier one that set the
/// same thing, so two clicks during a load can't act twice.
pub struct LoadQueue<V> {
    library: Entity<AppLibrary>,
    store: Writer,
    waiting: Waiting<V>,
}

impl<V: Queued> EventEmitter<Settled<V>> for LoadQueue<V> {}

impl<V: Queued> LoadQueue<V> {
    pub fn new(library: Entity<AppLibrary>, store: Writer) -> Self {
        LoadQueue {
            library,
            store,
            waiting: Waiting(HashMap::new()),
        }
    }

    /// The verbs that wait for a document, each Space's latest first.
    pub fn waiting(&self) -> impl Iterator<Item = &V> {
        self.waiting.0.values().flat_map(|verbs| verbs.iter().rev())
    }

    fn apply(&self, verb: &V, cx: &mut Context<Self>) -> Applied {
        let now = Clock::now(cx);
        self.library.update(cx, |library, cx| {
            cx.notify();
            verb.apply(library, now)
        })
    }

    /// Calls `verb`, loading and attaching the document it needs first
    /// when that isn't in memory.
    pub fn call(&mut self, verb: V, cx: &mut Context<Self>) {
        let space = match self.apply(&verb, cx) {
            Applied::Done => return cx.emit(Settled::Done(verb)),
            Applied::Refused => return,
            Applied::Failed(reason) => return cx.emit(Settled::Failed(reason)),
            Applied::Needs(space) => space,
        };
        cx.notify();
        if !self.waiting.push(space, verb) {
            return;
        }
        let load = load(&self.store, &self.library, space, cx);
        cx.spawn(async move |queue, cx| {
            let loaded = load.await;
            let _ = queue.update(cx, |queue, cx| {
                let waiting = queue.waiting.0.remove(&space).unwrap_or_default();
                cx.notify();
                if let Err(reason) = loaded {
                    return cx.emit(Settled::Failed(reason.into()));
                }
                for verb in waiting {
                    match queue.apply(&verb, cx) {
                        Applied::Done => cx.emit(Settled::Done(verb)),
                        Applied::Failed(reason) => cx.emit(Settled::Failed(reason)),
                        // The document is in memory, so no verb needs it
                        // now.
                        Applied::Refused | Applied::Needs(_) => {}
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{Block, BlockId, BlockKind, Change, Layout, Marks, OrderKey, Snapshot};

    fn document(space: SpaceId, layout: Layout) -> Document {
        let block = Block::from_stored(
            BlockId::from_bytes(&[1; 16]).unwrap(),
            space,
            None,
            OrderKey::from_bytes(vec![0x80]).unwrap(),
            BlockKind::Paragraph,
            "a thought".into(),
            Marks::from_spans("a thought", &[]).unwrap(),
            None,
        )
        .unwrap();
        match layout {
            Layout::Pages => Document::pages(space, vec![block], vec![]).unwrap(),
            Layout::Canvas => Document::canvas(space, None, vec![], vec![], vec![]).unwrap(),
            Layout::Pdf => unreachable!("a PDF note has no document"),
        }
    }

    /// A move of a block to a Space, as the Inbox queues one.
    #[derive(Debug, PartialEq)]
    struct Move(u8, SpaceId);

    impl Queued for Move {
        fn replaces(&self, earlier: &Self) -> bool {
            self.0 == earlier.0
        }

        fn apply(&self, _: &mut AppLibrary, _: Timestamp) -> Applied {
            Applied::Refused
        }
    }

    #[test]
    fn the_last_move_queued_for_a_block_is_the_only_one_that_waits() {
        let now = Timestamp::from_millis(1_000);
        let mut library = Library::open(Snapshot::default(), Vec::<Vec<Change>>::new(), now);
        let [a, b] =
            [Layout::Pages, Layout::Canvas].map(|layout| library.create_space(layout, now));
        let mut waiting = Waiting(HashMap::new());

        assert!(
            waiting.push(a, Move(1, a)),
            "the first verb starts a's load"
        );
        assert!(
            !waiting.push(a, Move(2, a)),
            "a second waits for the same load"
        );
        assert!(
            waiting.push(b, Move(1, b)),
            "and b's load starts for block 1"
        );

        assert_eq!(
            (waiting.0.get(&a), waiting.0.get(&b)),
            (Some(&vec![Move(2, a)]), Some(&vec![Move(1, b)])),
            "block 1 waits for b alone, though a's load began for it"
        );

        assert!(!waiting.push(b, Move(2, b)));

        assert_eq!(
            (waiting.0.get(&a), waiting.0.get(&b)),
            (Some(&vec![]), Some(&vec![Move(1, b), Move(2, b)])),
            "a's load still has its entry with nothing behind it"
        );
        assert!(
            !waiting.push(a, Move(3, a)),
            "so a verb made now doesn't start a second load of a"
        );
    }

    #[test]
    fn a_load_is_ok_only_when_the_document_is_in_memory_afterwards() {
        let now = Timestamp::from_millis(1_000);
        let mut library = Library::open(Snapshot::default(), Vec::<Vec<Change>>::new(), now);
        let space = library.create_space(Layout::Pages, now);
        let inbox = SpaceId::INBOX;

        assert_eq!(
            attach(&mut library, inbox, Ok(document(inbox, Layout::Pages)), now),
            Err("the note loaded but couldn\u{2019}t be opened".to_owned()),
            "this library has no Inbox, so the document can't attach, and a capture \
             that loaded it must not load it again"
        );
        assert!(library.document(inbox).is_none());
        assert_eq!(
            attach(
                &mut library,
                space,
                Ok(document(space, Layout::Canvas)),
                now
            ),
            Ok(()),
            "a new Space's document is in memory already, whatever was loaded"
        );
        assert_eq!(
            attach(
                &mut library,
                inbox,
                Err(LoadError::Corrupt {
                    reason: "block 3 has marks past its text".into()
                }),
                now
            ),
            Err("block 3 has marks past its text".to_owned())
        );
        assert_eq!(
            attach(&mut library, inbox, Err(LoadError::Stopped), now),
            Err("the storage thread stopped".to_owned())
        );
    }
}
