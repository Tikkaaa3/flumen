//! Notifications, and the reminders macOS shows while Flumen is closed.
//! macOS takes them only from an app, so a Flumen run outside `Flumen.app`,
//! as `cargo run` does, shows none.
//!
//! macOS asks the person once whether Flumen may show them. It asks when the
//! first thing that needs them is turned on, never as Flumen starts. After a
//! no only System Settings can allow them, and Flumen says so where
//! reminders are set ([`notices_off`]).

use std::collections::HashSet;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use flumen_model::Timestamp;
use gpui::App;
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AnyThread, define_class, msg_send};
use objc2_app_kit::NSApplicationDidBecomeActiveNotification;
use objc2_foundation::{
    NSArray, NSBundle, NSCalendar, NSCalendarIdentifierGregorian, NSDateComponents, NSError,
    NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSString, NSTimeZone,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNCalendarNotificationTrigger,
    UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use crate::platform::{Badge, REMINDER_TOAST_GROUP, ScheduledToast};

/// A reminder macOS showed itself this many seconds ago isn't shown again.
/// Both may do it when the Mac wakes after the reminder's time.
const JUST_SHOWN: f64 = 30.;
/// How long a quit waits for macOS to take the reminders, twice at most.
const LAST_WAIT: Duration = Duration::from_millis(500);

/// What macOS says about Flumen's notifications.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Permission {
    Unasked,
    On,
    Off,
}

enum Heard {
    /// A click on a notification.
    Click,
    /// The permission changed.
    Permission,
}

/// What waits for the person's answer, and gets it.
type Then = Box<dyn FnOnce(bool) + Send>;

struct Schedule {
    /// The reminders to come, once the app has said which.
    reminders: Option<Vec<ScheduledToast>>,
    /// The ids macOS was given for them.
    given: HashSet<String>,
}

static PERMISSION: Mutex<Permission> = Mutex::new(Permission::Unasked);
/// While macOS asks.
static ASKING: Mutex<Option<Vec<Then>>> = Mutex::new(None);
static SCHEDULE: Mutex<Option<Schedule>> = Mutex::new(None);
static HEARD: OnceLock<async_channel::Sender<Heard>> = OnceLock::new();
/// The folder this run's notes are in. A test folder's run must not touch
/// the reminders of the person's own notes, which macOS keeps in one list.
static FOLDER: OnceLock<String> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `None` outside an app, where asking for the center ends the process.
fn center() -> Option<Retained<UNUserNotificationCenter>> {
    NSBundle::mainBundle().bundleIdentifier()?;
    Some(UNUserNotificationCenter::currentNotificationCenter())
}

/// Hears from macOS from now on: `clicked` runs after a click on a
/// notification, also the one that started Flumen. The windows are drawn
/// again when the permission changes. Asks the person nothing.
pub fn hear_notices(data_dir: &Path, clicked: fn(&mut App), cx: &mut App) {
    let Some(center) = center() else {
        return;
    };
    let (heard, events) = async_channel::unbounded();
    if HEARD.set(heard).is_err() {
        return;
    }
    let _ = FOLDER.set(data_dir.to_string_lossy().into_owned());
    let delegate = Delegate::new();
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The person may come back from System Settings.
    let active = RcBlock::new(|_: NonNull<NSNotification>| read_permission());
    // SAFETY: AppKit's own notification, heard on the thread that sends it.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationDidBecomeActiveNotification),
            None,
            None,
            &active,
        )
    };
    // Both stay for as long as Flumen runs, and macOS holds neither.
    std::mem::forget((delegate, observer));
    read_permission();
    cx.spawn(async move |cx| {
        while let Ok(heard) = events.recv().await {
            cx.update(|cx| match heard {
                Heard::Click => clicked(cx),
                Heard::Permission => cx.refresh_windows(),
            });
        }
    })
    .detach();
}

/// Whether macOS keeps Flumen's notifications from showing.
pub fn notices_off() -> bool {
    *lock(&PERMISSION) == Permission::Off
}

/// Opens Flumen's notifications in System Settings.
pub fn open_notice_settings() {
    let app = NSBundle::mainBundle().bundleIdentifier();
    let id = app.map(|id| format!("?id={id}")).unwrap_or_default();
    let page = format!("x-apple.systempreferences:com.apple.Notifications-Settings.extension{id}");
    if let Err(error) = std::process::Command::new("/usr/bin/open")
        .arg(page)
        .spawn()
    {
        eprintln!("flumen: System Settings didn't open: {error}");
    }
}

fn read_permission() {
    let Some(center) = center() else {
        return;
    };
    let read = RcBlock::new(|settings: NonNull<UNNotificationSettings>| {
        // Until the person answers, macOS says it is denied.
        if lock(&ASKING).is_some() {
            return;
        }
        // SAFETY: the settings are valid for the call.
        let now = match unsafe { settings.as_ref() }.authorizationStatus() {
            UNAuthorizationStatus::NotDetermined => Permission::Unasked,
            UNAuthorizationStatus::Denied => Permission::Off,
            _ => Permission::On,
        };
        if std::mem::replace(&mut *lock(&PERMISSION), now) == now {
            return;
        }
        if let Some(heard) = HEARD.get() {
            let _ = heard.try_send(Heard::Permission);
        }
        // What macOS got before it was allowed to show it may be lost.
        if now == Permission::On {
            give_schedule();
        }
    });
    center.getNotificationSettingsWithCompletionHandler(&read);
}

/// Has macOS ask the person if it never did, then runs `then` with whether
/// Flumen may show notifications.
fn ask(then: impl FnOnce(bool) + Send + 'static) {
    let Some(center) = center() else {
        return;
    };
    {
        let mut asking = lock(&ASKING);
        if let Some(waiting) = &mut *asking {
            waiting.push(Box::new(then));
            return;
        }
        *asking = Some(vec![Box::new(then)]);
    }
    let answered = RcBlock::new(|allowed: Bool, _: *mut NSError| {
        let waiting = lock(&ASKING).take().unwrap_or_default();
        read_permission();
        for then in waiting {
            then(allowed.as_bool());
        }
    });
    center.requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert,
        &answered,
    );
}

/// Something that shows notifications was turned on.
pub fn register_toasts() {
    ask(|_| {});
}

/// Shows a notification, in place of the last one of its kind.
pub fn notify(badge: Badge, title: impl Into<String>, body: impl Into<String>) {
    let kind = match badge {
        Badge::Done => "interval",
        Badge::Bell => "test",
        Badge::None => "move",
    };
    let (title, body) = (title.into(), body.into());
    ask(move |allowed| {
        if let Some(center) = center().filter(|_| allowed) {
            give(&center, kind, &title, &body, None);
        }
    });
}

/// Shows the reminder with this `tag`, which macOS then won't show itself.
pub fn notify_tagged(
    title: impl Into<String>,
    body: impl Into<String>,
    tag: String,
    _group: &'static str,
) {
    let (title, body) = (title.into(), body.into());
    ask(move |allowed| {
        let Some(listed_in) = center().filter(|_| allowed) else {
            return;
        };
        let id = reminder_id(&tag);
        let listed = RcBlock::new(move |shown: NonNull<NSArray<UNNotification>>| {
            // SAFETY: the list is valid for the call.
            let shown = unsafe { shown.as_ref() }.iter().any(|notice| {
                notice.request().identifier().to_string() == id
                    && notice.date().timeIntervalSinceNow() > -JUST_SHOWN
            });
            if let Some(center) = center().filter(|_| !shown) {
                give(&center, &id, &title, &body, None);
            }
        });
        listed_in.getDeliveredNotificationsWithCompletionHandler(&listed);
    });
}

/// Has macOS show these reminders at their times, and no others of this
/// folder, also once Flumen has quit.
pub fn sync_scheduled_toasts(toasts: Vec<ScheduledToast>) {
    lock(&SCHEDULE)
        .get_or_insert_with(|| Schedule {
            reminders: None,
            given: HashSet::new(),
        })
        .reminders = Some(toasts);
    give_schedule();
}

fn give_schedule() {
    let Some(asked) = center() else {
        return;
    };
    let known = RcBlock::new(|known: NonNull<NSArray<UNNotificationRequest>>| {
        // The newest list, whatever order these calls come in.
        let mut schedule = lock(&SCHEDULE);
        let Some(Schedule {
            reminders: Some(reminders),
            given,
        }) = &mut *schedule
        else {
            return;
        };
        let Some(center) = center() else {
            return;
        };
        let ours = reminder_id("");
        // SAFETY: the list is valid for the call.
        let known = unsafe { known.as_ref() }.iter();
        given.extend(
            known
                .map(|request| request.identifier().to_string())
                .filter(|id| id.starts_with(&ours)),
        );
        let wanted: HashSet<String> = reminders.iter().map(|r| reminder_id(&r.tag)).collect();
        let gone: Vec<_> = given
            .difference(&wanted)
            .map(|id| NSString::from_str(id))
            .collect();
        if !gone.is_empty() {
            center.removePendingNotificationRequestsWithIdentifiers(&NSArray::from_retained_slice(
                &gone,
            ));
        }
        for r in reminders {
            give(&center, &reminder_id(&r.tag), &r.title, &r.body, Some(r.at));
        }
        *given = wanted;
    });
    asked.getPendingNotificationRequestsWithCompletionHandler(&known);
}

/// Waits until macOS has the reminders given to it, as Flumen ends.
pub fn finish_schedule() {
    // The first answer comes after `give_schedule`'s, which then gives the
    // reminders, and the second after those.
    for _ in 0..2 {
        let Some(center) = center() else {
            return;
        };
        let (done, waits) = mpsc::channel();
        let told = RcBlock::new(move |_: NonNull<NSArray<UNNotificationRequest>>| {
            let _ = done.send(());
        });
        center.getPendingNotificationRequestsWithCompletionHandler(&told);
        if waits.recv_timeout(LAST_WAIT).is_err() {
            return;
        }
    }
}

/// What macOS knows a task's reminder by. The same one replaces it, both
/// while it waits and once it shows.
fn reminder_id(tag: &str) -> String {
    let folder = FOLDER.get().map_or("", String::as_str);
    format!("{REMINDER_TOAST_GROUP}:{folder}:{tag}")
}

/// Hands macOS a notification to show now or `at` a time. It is silent, as
/// Flumen plays its own sounds.
fn give(
    center: &UNUserNotificationCenter,
    id: &str,
    title: &str,
    body: &str,
    at: Option<Timestamp>,
) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    let trigger = at.map(trigger);
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(id),
        &content,
        trigger.as_deref().map(|trigger| &**trigger),
    );
    let taken = RcBlock::new(|error: *mut NSError| {
        // SAFETY: an error is valid for the call, and null when there is none.
        if let Some(error) = unsafe { error.as_ref() } {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                eprintln!(
                    "flumen: a notification failed: {}",
                    error.localizedDescription()
                );
            });
        }
    });
    center.addNotificationRequest_withCompletionHandler(&request, Some(&taken));
}

/// The moment `at`, whatever the Mac's time zone is by then.
fn trigger(at: Timestamp) -> Retained<UNCalendarNotificationTrigger> {
    // Up to the next whole second, so it is never early.
    let seconds = at.as_millis().saturating_add(999).div_euclid(1000);
    let day = flumen_model::Day::from_days(seconds.div_euclid(86_400) as i32);
    let of_day = seconds.rem_euclid(86_400);
    let (year, month, date) = day.civil();
    let parts = NSDateComponents::new();
    // SAFETY: a constant of the system's.
    let gregorian = unsafe { NSCalendarIdentifierGregorian };
    parts.setCalendar(NSCalendar::calendarWithIdentifier(gregorian).as_deref());
    parts.setTimeZone(Some(&NSTimeZone::timeZoneForSecondsFromGMT(0)));
    parts.setYear(year as isize);
    parts.setMonth(month as isize);
    parts.setDay(date as isize);
    parts.setHour((of_day / 3600) as isize);
    parts.setMinute((of_day / 60 % 60) as isize);
    parts.setSecond((of_day % 60) as isize);
    UNCalendarNotificationTrigger::triggerWithDateMatchingComponents_repeats(&parts, false)
}

define_class!(
    /// What macOS calls about Flumen's notifications, on any thread.
    // SAFETY: `NSObject` asks nothing of a subclass, and this one has no
    // `Drop`.
    #[unsafe(super(NSObject))]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Without this none shows while Flumen is in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn shows(
            &self,
            _: &UNUserNotificationCenter,
            _: &UNNotification,
            answer: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            answer
                .call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(
            &self,
            _: &UNUserNotificationCenter,
            _: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            if let Some(heard) = HEARD.get() {
                let _ = heard.try_send(Heard::Click);
            }
            done.call(());
        }
    }
);

impl Delegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: `NSObject`'s own `init`.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reminder_comes_at_its_moment_and_never_early() {
        // A minute from now in whole seconds, and one with a part of one.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        for (ms, seconds) in [(0, 60), (1, 61), (999, 61)] {
            let at = Timestamp::from_millis((now + 60) * 1000 + ms);
            let next = trigger(at).nextTriggerDate().unwrap();
            assert_eq!(next.timeIntervalSince1970() as i64, now + seconds, "{ms}");
        }
        assert!(
            trigger(Timestamp::from_millis((now - 60) * 1000))
                .nextTriggerDate()
                .is_none(),
            "one that has passed never comes"
        );
    }

    /// Tests run outside an app, where asking for the center would end them.
    #[test]
    fn outside_an_app_nothing_is_asked_or_shown() {
        assert!(center().is_none());
        register_toasts();
        notify(Badge::Done, "a", "b");
        sync_scheduled_toasts(vec![]);
        finish_schedule();
        assert!(!notices_off());
        assert!(lock(&ASKING).is_none());
    }
}
