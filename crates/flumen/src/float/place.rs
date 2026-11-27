//! Where the icon goes, in physical pixels. A stored place is an
//! `IconOffset`, logical pixels from its monitor's top-left corner, and
//! these functions are the only ones that turn one into a rectangle or back.

use flumen_model::{IconOffset, IconPlace};

use crate::platform::{Monitor, PhysRect};

/// The disc's side in logical pixels. A multiple of 4, so it is a whole
/// number of physical pixels at 125%, 150%, and 175%.
pub const SIDE: f32 = 40.;
/// How far in from the work area's right edge the disc rests at first.
const INSET: f32 = 12.;

/// The icon window's side in physical pixels on a monitor at `dpi`.
pub fn side(dpi: u32) -> i32 {
    physical(SIDE, dpi)
}

fn physical(logical: f32, dpi: u32) -> i32 {
    (logical * dpi as f32 / 96.).round() as i32
}

fn logical(physical: i32, dpi: u32) -> i64 {
    (physical as f32 * 96. / dpi as f32).round() as i64
}

/// The middle of the work area's right edge, a little in from it. Windows
/// puts its notifications in the bottom-right corner, so the icon keeps
/// clear of them.
pub fn default_place(monitor: &Monitor) -> PhysRect {
    let (work, side) = (monitor.work, side(monitor.dpi));
    PhysRect {
        x: work.x + work.w - physical(INSET, monitor.dpi) - side,
        y: work.y + (work.h - side) / 2,
        w: side,
        h: side,
    }
}

/// The icon at `offset` on `monitor`, moved inside its work area, so a
/// taskbar that moved or a lower resolution never hides it.
pub fn icon_on(monitor: &Monitor, offset: IconOffset) -> PhysRect {
    let side = side(monitor.dpi);
    let rect = PhysRect {
        x: monitor.bounds.x + physical(f32::from(offset.x()), monitor.dpi),
        y: monitor.bounds.y + physical(f32::from(offset.y()), monitor.dpi),
        w: side,
        h: side,
    };
    settle(rect, monitor.work)
}

/// Where `rect`'s top-left corner is on `monitor`, rounded to whole logical
/// pixels. A corner left of or above the monitor counts as its edge.
pub fn offset_of(rect: PhysRect, monitor: &Monitor) -> IconOffset {
    let axis = |from: i32| logical(from, monitor.dpi).clamp(0, *IconOffset::AXIS.end());
    let x = axis(rect.x - monitor.bounds.x);
    let y = axis(rect.y - monitor.bounds.y);
    IconOffset::new(x, y).expect("clamped to the axis")
}

/// `rect` moved by the least distance that puts all of it inside `work`.
/// One larger than `work` keeps its top-left corner on `work`'s.
pub fn settle(rect: PhysRect, work: PhysRect) -> PhysRect {
    let axis = |at: i32, len: i32, from: i32, room: i32| at.min(from + room - len).max(from);
    PhysRect {
        x: axis(rect.x, rect.w, work.x, work.w),
        y: axis(rect.y, rect.h, work.y, work.h),
        ..rect
    }
}

/// The monitor that holds `rect`'s centre, or the nearest one when the
/// centre is between monitors.
pub fn holder(rect: PhysRect, monitors: &[Monitor]) -> Option<&Monitor> {
    let (cx, cy) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
    let gap = |from: i32, len: i32, at: i32| (from - at).max(at - (from + len - 1)).max(0) as i64;
    monitors.iter().min_by_key(|monitor| {
        let b = monitor.bounds;
        let (dx, dy) = (gap(b.x, b.w, cx), gap(b.y, b.h, cy));
        dx * dx + dy * dy
    })
}

/// Where a dropped icon comes to rest: where it was let go, on the monitor
/// that holds its centre, at that monitor's size, moved only as far as it
/// takes to be inside the work area, and exactly where its offset reopens
/// it. It floats wherever the person puts it; the user chose that over
/// snapping to an edge on 2026-11-21.
pub fn dropped(rect: PhysRect, monitors: &[Monitor]) -> Option<(&Monitor, IconOffset, PhysRect)> {
    let monitor = holder(rect, monitors)?;
    let side = side(monitor.dpi);
    let settled = settle(
        PhysRect {
            w: side,
            h: side,
            ..rect
        },
        monitor.work,
    );
    let offset = offset_of(settled, monitor);
    Some((monitor, offset, icon_on(monitor, offset)))
}

/// Where the icon opens. Among the connected monitors, the one whose place
/// is the latest, at that place. With none, the default place on the
/// primary monitor. `Library::place_icon` never writes two places at the
/// same time, so the latest is never a tie.
pub fn start<'a>(
    places: impl IntoIterator<Item = &'a IconPlace>,
    monitors: &[Monitor],
) -> Option<(&Monitor, PhysRect)> {
    let latest = places
        .into_iter()
        .filter_map(|place| {
            let monitor = monitors.iter().find(|m| m.key == *place.monitor())?;
            Some((place, monitor))
        })
        .max_by_key(|(place, _)| place.placed_at());
    match latest {
        Some((place, monitor)) => Some((monitor, icon_on(monitor, place.offset()))),
        None => {
            let primary = monitors.iter().find(|m| m.primary).or(monitors.first())?;
            Some((primary, default_place(primary)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::Timestamp;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> PhysRect {
        PhysRect { x, y, w, h }
    }

    /// The reference PC: `\\.\DISPLAY2`, the primary at 100% with a 48 px
    /// taskbar, and `\\.\DISPLAY1` to its left at 125% with a 60 px one.
    fn primary() -> Monitor {
        Monitor::fake(
            r"\\.\DISPLAY2",
            rect(0, 0, 1920, 1080),
            rect(0, 0, 1920, 1032),
            96,
            true,
        )
    }

    fn left() -> Monitor {
        Monitor::fake(
            r"\\.\DISPLAY1",
            rect(-1920, 0, 1920, 1080),
            rect(-1920, 0, 1920, 1020),
            120,
            false,
        )
    }

    fn at(dpi: u32) -> Monitor {
        Monitor::fake(
            "m",
            rect(-1920, -200, 3840, 2160),
            rect(-1920, -200, 3840, 2100),
            dpi,
            false,
        )
    }

    fn offset(x: i64, y: i64) -> IconOffset {
        IconOffset::new(x, y).unwrap()
    }

    fn place(monitor: &Monitor, x: i64, y: i64, ms: i64) -> IconPlace {
        IconPlace::from_stored(
            monitor.key.clone(),
            offset(x, y),
            Timestamp::from_millis(ms),
        )
    }

    #[test]
    fn an_offset_comes_back_from_its_rect_at_every_scale() {
        for monitor in [primary(), left(), at(96), at(120), at(144), at(168)] {
            let side = side(monitor.dpi);
            for x in 0..400 {
                let y = (x * 7) % 400;
                let icon = icon_on(&monitor, offset(x, y));
                assert_eq!((icon.w, icon.h), (side, side), "dpi {}", monitor.dpi);
                assert_eq!(
                    offset_of(icon, &monitor),
                    offset(x, y),
                    "dpi {} at {x},{y}",
                    monitor.dpi
                );
                let (_, at, rest) = dropped(icon, std::slice::from_ref(&monitor)).unwrap();
                assert_eq!(icon_on(&monitor, at), rest, "dpi {}", monitor.dpi);
            }
        }
    }

    #[test]
    fn the_side_is_40_logical_px() {
        let sides = [96, 120, 144, 168].map(side);
        assert_eq!(sides, [40, 50, 60, 70]);
    }

    #[test]
    fn a_stored_place_is_settled_inside_the_work_area_at_every_edge() {
        let monitor = primary();
        let cases = [
            ((0, 0), (0, 0)),
            ((1900, 10), (1880, 10)),
            ((10, 1060), (10, 992)),
            ((32767, 32767), (1880, 992)),
        ];
        for ((x, y), (left, top)) in cases {
            assert_eq!(
                icon_on(&monitor, offset(x, y)),
                rect(left, top, 40, 40),
                "{x},{y}"
            );
        }
        let work = rect(-1920, 0, 1920, 1020);
        let moved = [
            (rect(-1950, 500, 70, 70), rect(-1920, 500, 70, 70)),
            (rect(-30, 500, 70, 70), rect(-70, 500, 70, 70)),
            (rect(-900, -40, 70, 70), rect(-900, 0, 70, 70)),
            (rect(-900, 1000, 70, 70), rect(-900, 950, 70, 70)),
            (rect(-5000, 5000, 70, 70), rect(-1920, 950, 70, 70)),
            (rect(-900, 500, 70, 70), rect(-900, 500, 70, 70)),
        ];
        for (from, to) in moved {
            let settled = settle(from, work);
            assert_eq!(settled, to, "{from:?}");
            assert!(work.contains(settled), "{from:?}");
        }
        assert_eq!(
            settle(rect(50, 50, 3000, 70), work),
            rect(-1920, 50, 3000, 70)
        );
    }

    #[test]
    fn a_dropped_icon_stays_where_it_was_let_go_inside_the_work_area() {
        let monitors = [primary(), left()];
        let (monitor, at, rect_) = dropped(rect(-900, 300, 40, 40), &monitors).unwrap();
        assert_eq!(monitor.key, left().key, "the centre is on the left monitor");
        assert_eq!(
            rect_,
            rect(-900, 300, 50, 50),
            "where it was let go, at that monitor's size"
        );
        assert_eq!(at, offset(816, 240));

        let (_, _, rect_) = dropped(rect(900, 400, 40, 40), &monitors).unwrap();
        assert_eq!(rect_, rect(900, 400, 40, 40), "in the middle, the middle");

        let (_, _, rect_) = dropped(rect(-40, 300, 40, 40), &monitors).unwrap();
        assert_eq!(
            rect_,
            rect(-50, 300, 50, 50),
            "partly off its monitor, just inside"
        );

        let (monitor, at, rect_) = dropped(rect(1900, 1050, 40, 40), &monitors).unwrap();
        assert_eq!(monitor.key, primary().key);
        assert_eq!(
            (at, rect_),
            (offset(1880, 992), rect(1880, 992, 40, 40)),
            "past a corner, just inside it"
        );

        let (monitor, _, rect_) = dropped(rect(-900, 2000, 70, 70), &monitors).unwrap();
        assert_eq!(monitor.key, left().key, "below both, the nearest");
        assert_eq!(rect_, rect(-900, 970, 50, 50));
        assert!(dropped(rect(0, 0, 40, 40), &[]).is_none());
    }

    #[test]
    fn the_icon_starts_on_the_latest_place_among_the_monitors_plugged_in() {
        let monitors = [left(), primary()];
        let (monitor, at) = start([], &monitors).unwrap();
        assert_eq!(monitor.key, primary().key, "no place: the primary");
        assert_eq!(at, default_place(&primary()));

        let gone = Monitor::fake(
            r"\\.\DISPLAY9",
            rect(1920, 0, 1920, 1080),
            rect(1920, 0, 1920, 1040),
            96,
            false,
        );
        let unplugged = [place(&gone, 10, 10, 9000)];
        let (monitor, at) = start(&unplugged, &monitors).unwrap();
        assert_eq!(
            (monitor.key.clone(), at),
            (primary().key, default_place(&primary())),
            "only unplugged monitors have places"
        );

        let places = [
            place(&left(), 80, 80, 3000),
            place(&gone, 10, 10, 9000),
            place(&primary(), 100, 200, 2000),
        ];
        let (monitor, at) = start(&places, &monitors).unwrap();
        assert_eq!(monitor.key, left().key, "the latest plugged in");
        assert_eq!(at, rect(-1820, 100, 50, 50));

        let only_primary = [primary()];
        let (monitor, at) = start(&places, &only_primary).unwrap();
        assert_eq!(monitor.key, primary().key);
        assert_eq!(at, rect(100, 200, 40, 40));

        assert!(start(&places, &[]).is_none());
        let no_primary = [left()];
        assert_eq!(start([], &no_primary).unwrap().0.key, left().key);
    }

    #[test]
    fn the_default_place_is_the_middle_of_the_right_edge_at_every_scale() {
        let cases = [
            (rect(0, 0, 1920, 1032), 96, rect(1868, 496, 40, 40)),
            (rect(0, 0, 1920, 1008), 144, rect(1842, 474, 60, 60)),
            (rect(-1920, 0, 1920, 1020), 120, rect(-65, 485, 50, 50)),
        ];
        for (work, dpi, want) in cases {
            let monitor = Monitor::fake("m", work, work, dpi, true);
            let place = default_place(&monitor);
            assert_eq!(place, want, "dpi {dpi}");
            assert!(work.contains(place), "dpi {dpi}");
        }
    }
}
