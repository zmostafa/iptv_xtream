//! 2D spatial focus navigation for TV remotes (D-pad Up/Down/Left/Right).
//!
//! Slint's built-in focus traversal is 1D (`Tab`/`Backtab`), which makes Up/Down move horizontally
//! along rows. This walks the live item tree, moves focus to the closest enabled, tab-focusable
//! `FocusScope` in the requested direction `(dx, dy)`, and scrolls any ancestor `Flickable`
//! (vertical or horizontal) so the newly focused item is visible.

use slint::private_unstable_api::re_exports::{
    Clip, Flickable, FocusReason, FocusScope, ItemWeak, LogicalLength, LogicalPoint, WindowInner,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Sidebar,
    TopBar,
    Content,
}

struct Candidate {
    item: ItemWeak,
    flickables: Vec<ItemWeak>,
    zone: Zone,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    cx: f32,
    cy: f32,
}

fn sidebar_boundary() -> f32 {
    if cfg!(target_os = "android") {
        72.0
    } else {
        234.0
    }
}

fn zone_for(x: f32, y: f32, w: f32, h: f32, in_flickable: bool) -> Zone {
    // Items inside a Flickable/ListView belong to Content even when scrolled above y=68.
    if in_flickable {
        return Zone::Content;
    }
    let sb = sidebar_boundary();
    if x + w <= sb {
        Zone::Sidebar
    } else if y + h <= 68.0 {
        Zone::TopBar
    } else {
        Zone::Content
    }
}

fn dir_label(dx: i32, dy: i32) -> &'static str {
    match (dx, dy) {
        (0, -1) => "UP",
        (0, 1) => "DOWN",
        (-1, 0) => "LEFT",
        (1, 0) => "RIGHT",
        _ => "INIT",
    }
}

/// Ensures a live focusable item owns focus (e.g. after async model refreshes destroy the
/// previously focused card/shelf on Android TV, which would otherwise drop all D-pad events).
pub fn ensure_focus(window: &slint::Window) {
    let inner = WindowInner::from_pub(window);
    let reason = match inner.focus_item.borrow().upgrade() {
        None => Some("focus_item=None"),
        Some(item) => {
            if let Some(scope) = item.downcast::<FocusScope>() {
                let geom = item.geometry();
                if !scope.as_pin_ref().enabled() {
                    Some("disabled FocusScope")
                } else if geom.width() <= 1.0 || geom.height() <= 1.0 {
                    Some("zero-size FocusScope")
                } else {
                    None
                }
            } else {
                None
            }
        }
    };
    if let Some(why) = reason {
        log::info!("[NAV] ensure_focus: recovering focus ({why})");
        move_focus(window, 0, 0);
    }
}

/// If focus landed on the sidebar before the page's content loaded (e.g. Discover hero on startup),
/// move focus into the main content area.
#[cfg(target_os = "android")]
pub fn focus_content_if_sidebar(window: &slint::Window) {
    let inner = WindowInner::from_pub(window);
    let on_sidebar = match inner.focus_item.borrow().upgrade() {
        None => true,
        Some(item) => {
            let pos = item.map_to_window(LogicalPoint::default());
            let geom = item.geometry();
            pos.x as f32 + geom.width() as f32 <= sidebar_boundary()
        }
    };
    if on_sidebar {
        move_focus(window, 0, 0);
    }
}

/// Focuses the first row inside the Sources modal list (a wide `FocusScope` inside the sheet's
/// `ListView`) so pressing OK immediately plays provider #1 and pressing Down moves to #2.
#[cfg(target_os = "android")]
pub fn focus_first_source(window: &slint::Window) {
    let inner = WindowInner::from_pub(window);
    let Some(root) = inner.window_item_rc() else {
        return;
    };
    let mut best: Option<(f32, _)> = None;
    let mut stack = vec![root];
    while let Some(item) = stack.pop() {
        if let Some(clip) = item.downcast::<Clip>() {
            let geom = item.geometry();
            if clip.as_pin_ref().clip() && geom.width() <= 0.0 && geom.height() <= 0.0 {
                continue;
            }
        }
        if let Some(scope) = item.downcast::<FocusScope>() {
            if scope.as_pin_ref().enabled() {
                let geom = item.geometry();
                let w = geom.width() as f32;
                let h = geom.height() as f32;
                if w >= 400.0 && w < 850.0 && h >= 40.0 && h < 300.0 {
                    let pos = item.map_to_window(LogicalPoint::default());
                    let y = pos.y as f32;
                    if y >= 140.0 && best.as_ref().is_none_or(|(by, _)| y < *by) {
                        best = Some((y, item.clone()));
                    }
                }
            }
        }
        let mut child = item.first_child();
        while let Some(c) = child {
            let next = c.next_sibling();
            stack.push(c);
            child = next;
        }
    }
    if let Some((y, target)) = best {
        log::info!("[NAV] focus_first_source -> row at y={y:.0}");
        inner.set_focus_item(&target, true, FocusReason::TabNavigation);
    }
}

/// Moves focus in direction `(dx, dy)` where `dx, dy` are in `{-1, 0, 1}`.
/// When `(dx, dy) == (0, 0)`, focuses the top-left-most focusable item.
pub fn move_focus(window: &slint::Window, dx: i32, dy: i32) {
    let inner = WindowInner::from_pub(window);
    let Some(root) = inner.window_item_rc() else {
        return;
    };

    let scale = window.scale_factor().max(1.0);
    let win_size = window.size();
    let win_w = win_size.width as f32 / scale;
    let win_h = win_size.height as f32 / scale;

    let current = inner.focus_item.borrow().upgrade();

    // Depth-first walk over the live item tree. Note: we must NOT prune on `item.is_visible()`,
    // because layout wrappers (`HorizontalLayout`/`VerticalLayout`) have 0x0 geometry and
    // off-screen items inside `Flickable`/`ListView` report `is_visible() == false`.
    let mut candidates = Vec::new();
    let mut stack = vec![(root, Vec::<ItemWeak>::new())];
    while let Some((item, mut flickables)) = stack.pop() {
        // Skip explicitly hidden subtrees (`visible: false` compiles to a zero-size Clip).
        if let Some(clip) = item.downcast::<Clip>() {
            let geom = item.geometry();
            if clip.as_pin_ref().clip() && geom.width() <= 0.0 && geom.height() <= 0.0 {
                continue;
            }
        }

        if item.downcast::<Flickable>().is_some() {
            flickables.push(item.downgrade());
        }

        if let Some(scope) = item.downcast::<FocusScope>() {
            let pin = scope.as_pin_ref();
            if pin.enabled() && pin.focus_on_tab_navigation() {
                let geom = item.geometry();
                let w = geom.width() as f32;
                let h = geom.height() as f32;
                if w > 1.0 && h > 1.0 {
                    let pos = item.map_to_window(LogicalPoint::default());
                    let x = pos.x as f32;
                    let y = pos.y as f32;
                    candidates.push(Candidate {
                        item: item.downgrade(),
                        zone: zone_for(x, y, w, h, !flickables.is_empty()),
                        flickables: flickables.clone(),
                        x,
                        y,
                        w,
                        h,
                        cx: x + w * 0.5,
                        cy: y + h * 0.5,
                    });
                }
            }
        }

        let mut child = item.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push((c, flickables.clone()));
        }
    }

    if candidates.is_empty() {
        log::info!("[NAV] {} -> no candidates (win={win_w:.0}x{win_h:.0})", dir_label(dx, dy));
        return;
    }

    let current_cand = current.as_ref().and_then(|cur| {
        let cur_weak = cur.downgrade();
        candidates.iter().find(|c| c.item == cur_weak)
    });

    // If nothing navigable is focused yet (or (0, 0) was requested), pick the top-left-most
    // on-screen item in Content.
    let Some(cur) = current_cand.filter(|_| dx != 0 || dy != 0) else {
        if let Some(first) = pick_initial(&candidates, win_w, win_h) {
            log::info!(
                "[NAV] {} -> initial {:?} ({:.0},{:.0} {:.0}x{:.0}) [n={}]",
                dir_label(dx, dy),
                first.zone,
                first.x,
                first.y,
                first.w,
                first.h,
                candidates.len()
            );
            if let Some(item) = first.item.upgrade() {
                inner.set_focus_item(&item, true, FocusReason::TabNavigation);
            }
        }
        return;
    };

    if let Some((best, reason, score)) = pick_in_direction(cur, &candidates, dx, dy, win_w, win_h) {
        log::info!(
            "[NAV] {} from {:?}({:.0},{:.0} {:.0}x{:.0} f={}) -> {:?}({:.0},{:.0} {:.0}x{:.0} f={}) [{reason} score={score:.1} n={}]",
            dir_label(dx, dy),
            cur.zone,
            cur.x,
            cur.y,
            cur.w,
            cur.h,
            cur.flickables.len(),
            best.zone,
            best.x,
            best.y,
            best.w,
            best.h,
            best.flickables.len(),
            candidates.len(),
        );
        scroll_into_view(best, &candidates);
        if let Some(target) = best.item.upgrade() {
            inner.set_focus_item(&target, true, FocusReason::TabNavigation);
        }
    } else {
        // Even if there is no further focusable widget in this direction (e.g. non-focusable
        // cast/info sections at the bottom of a Details page), still scroll the enclosing
        // vertical Flickable so every part of the page remains reachable with a TV remote.
        if dy != 0 && scroll_fallback(cur, dy) {
            return;
        }
        log::info!(
            "[NAV] {} from {:?}({:.0},{:.0} {:.0}x{:.0} f={}) -> NONE [n={}]",
            dir_label(dx, dy),
            cur.zone,
            cur.x,
            cur.y,
            cur.w,
            cur.h,
            cur.flickables.len(),
            candidates.len(),
        );
    }
}

fn on_screen(c: &Candidate, win_w: f32, win_h: f32) -> bool {
    c.x + c.w > 0.0 && c.x < win_w && c.y + c.h > 0.0 && c.y < win_h
}

/// Visible inside the main content viewport (not scrolled behind TopBar or off the bottom).
fn visible_in_content(c: &Candidate, win_w: f32, win_h: f32) -> bool {
    c.x + c.w > sidebar_boundary() - 4.0 && c.x < win_w && c.y + c.h > 64.0 && c.y < win_h
}

fn pick_initial(candidates: &[Candidate], win_w: f32, win_h: f32) -> Option<&Candidate> {
    candidates
        .iter()
        .filter(|c| c.zone == Zone::Content && visible_in_content(c, win_w, win_h))
        .min_by(|a, b| (a.y * 4.0 + a.x).total_cmp(&(b.y * 4.0 + b.x)))
        .or_else(|| {
            candidates
                .iter()
                .filter(|c| on_screen(c, win_w, win_h))
                .min_by(|a, b| (a.y * 4.0 + a.x).total_cmp(&(b.y * 4.0 + b.x)))
                .or_else(|| candidates.first())
        })
}

/// Checks if two candidates share a specific Flickable ancestor.
fn shares_flickable(a: &Candidate, b: &Candidate, flick: &ItemWeak) -> bool {
    a.flickables.contains(flick) && b.flickables.contains(flick)
}

fn score_candidate(cur: &Candidate, c: &Candidate, dx: i32, dy: i32) -> Option<(f32, bool)> {
    let (primary, secondary, overlap) = if dy > 0 {
        if c.cy <= cur.cy + 4.0 || c.y < cur.y + 2.0 {
            return None;
        }
        let overlap = cur.x.max(c.x) < (cur.x + cur.w).min(c.x + c.w);
        (c.cy - cur.cy, if overlap { 0.0 } else { (c.cx - cur.cx).abs() }, overlap)
    } else if dy < 0 {
        if c.cy >= cur.cy - 4.0 || c.y + c.h > cur.y + cur.h - 2.0 {
            return None;
        }
        let overlap = cur.x.max(c.x) < (cur.x + cur.w).min(c.x + cur.w);
        (cur.cy - c.cy, if overlap { 0.0 } else { (c.cx - cur.cx).abs() }, overlap)
    } else if dx > 0 {
        if c.cx <= cur.cx + 4.0 || c.x < cur.x + 2.0 {
            return None;
        }
        let overlap = cur.y.max(c.y) < (cur.y + cur.h).min(c.y + c.h);
        (c.cx - cur.cx, if overlap { 0.0 } else { (c.cy - cur.cy).abs() }, overlap)
    } else if dx < 0 {
        if c.cx >= cur.cx - 4.0 || c.x + c.w > cur.x + cur.w - 2.0 {
            return None;
        }
        let overlap = cur.y.max(c.y) < (cur.y + cur.h).min(c.y + c.h);
        (cur.cx - c.cx, if overlap { 0.0 } else { (c.cy - cur.cy).abs() }, overlap)
    } else {
        return None;
    };

    // Weight secondary axis more strongly so rows/columns stay aligned.
    Some((primary + 4.0 * secondary, overlap))
}

fn best_matching<'a>(
    cur: &Candidate,
    candidates: &'a [Candidate],
    dx: i32,
    dy: i32,
    mut allow: impl FnMut(&Candidate) -> bool,
) -> Option<(&'a Candidate, f32)> {
    let mut best: Option<(&Candidate, f32)> = None;
    for c in candidates {
        if c.item == cur.item || !allow(c) {
            continue;
        }
        let Some((score, _overlap)) = score_candidate(cur, c, dx, dy) else {
            continue;
        };
        if best.is_none_or(|(_, s)| score < s) {
            best = Some((c, score));
        }
    }
    best
}

/// When moving vertically (`dx == 0, dy != 0`) into a different horizontal shelf (`Flickable` nested
/// inside the page's vertical `Flickable`), snap focus to the first (leftmost) card of that row
/// instead of keeping the previous row's horizontal column.
fn snap_to_shelf_start<'a>(
    cur: &Candidate,
    best: &'a Candidate,
    candidates: &'a [Candidate],
    dx: i32,
    dy: i32,
) -> &'a Candidate {
    if dx != 0 || dy == 0 || best.flickables.len() < 2 {
        return best;
    }
    let Some(target_shelf) = best.flickables.last() else {
        return best;
    };
    if cur.flickables.last().is_some_and(|s| s == target_shelf) {
        return best;
    }
    candidates
        .iter()
        .filter(|c| c.zone == best.zone && c.flickables.last().is_some_and(|s| s == target_shelf))
        .min_by(|a, b| a.x.total_cmp(&b.x))
        .unwrap_or(best)
}

fn pick_in_direction<'a>(
    cur: &Candidate,
    candidates: &'a [Candidate],
    dx: i32,
    dy: i32,
    win_w: f32,
    win_h: f32,
) -> Option<(&'a Candidate, &'static str, f32)> {
    let same_row = |c: &Candidate| {
        dx == 0 || (c.cy - cur.cy).abs() <= cur.h.max(c.h).max(120.0)
    };

    // Inside a horizontal shelf (a Flickable nested inside the page's vertical Flickable):
    // - LEFT / RIGHT stay strictly inside that shelf (RIGHT stops at the end of the row;
    //   LEFT at the first card exits cleanly to the Sidebar instead of jumping up/down to another row).
    if dx != 0 && cur.zone == Zone::Content && cur.flickables.len() >= 2 {
        if let Some(shelf) = cur.flickables.last() {
            if let Some((best, score)) = best_matching(cur, candidates, dx, dy, |c| {
                c.zone == cur.zone && shares_flickable(cur, c, shelf)
            }) {
                return Some((best, "same-shelf", score));
            }
            if dx > 0 {
                // Reached the rightmost item of this shelf: stay put.
                return None;
            }
            // Reached the leftmost item of this shelf: jump cleanly to the Sidebar.
            return best_matching(cur, candidates, dx, dy, |c| {
                c.zone == Zone::Sidebar && on_screen(c, win_w, win_h)
            })
            .map(|(c, s)| (c, "shelf->sidebar", s));
        }
    }

    // Moving vertically (`dx == 0, dy != 0`) between rows on a page with horizontal shelves:
    // pick the closest row in `y` without penalizing horizontal offset, so short rows
    // (like a 1-2 item Continue Watching shelf) are never skipped in favor of a farther row.
    if dx == 0 && dy != 0 && cur.zone == Zone::Content {
        let cur_shelf = if cur.flickables.len() >= 2 { cur.flickables.last() } else { None };
        let has_shelves = cur_shelf.is_some()
            || candidates.iter().any(|c| c.zone == Zone::Content && c.flickables.len() >= 2);
        if has_shelves {
            let mut best: Option<(&Candidate, f32)> = None;
            for c in candidates {
                if c.item == cur.item || c.zone != Zone::Content {
                    continue;
                }
                if let Some(shelf) = cur_shelf {
                    if c.flickables.last() == Some(shelf) {
                        continue;
                    }
                }
                let primary = if dy > 0 {
                    if c.cy <= cur.cy + 4.0 || c.y < cur.y + 2.0 {
                        continue;
                    }
                    c.cy - cur.cy
                } else {
                    if c.cy >= cur.cy - 4.0 || c.y + c.h > cur.y + cur.h - 2.0 {
                        continue;
                    }
                    cur.cy - c.cy
                };
                // Tiny x tie-breaker only for items on the exact same vertical row (e.g. Hero buttons).
                let score = primary + 0.01 * (c.cx - cur.cx).abs();
                if best.is_none_or(|(_, s)| score < s) {
                    best = Some((c, score));
                }
            }
            if let Some((b, score)) = best {
                return Some((snap_to_shelf_start(cur, b, candidates, dx, dy), "nearest-row", score));
            }
        }
    }

    // 1. Inside a Flickable (shelf or scrolling page), prefer staying inside the innermost
    //    shared Flickable first. That way pressing UP while scrolled down scrolls up to items
    //    above in the same page instead of jumping out to the fixed TopBar Search field, and
    //    pressing LEFT/RIGHT inside a horizontal shelf scrolls through all its cards before
    //    leaving the shelf.
    for flick in cur.flickables.iter().rev() {
        if let Some((best, score)) = best_matching(cur, candidates, dx, dy, |c| {
            c.zone == cur.zone && shares_flickable(cur, c, flick) && same_row(c)
        }) {
            return Some((snap_to_shelf_start(cur, best, candidates, dx, dy), "same-flickable", score));
        }
    }

    // 2. Stay in the same zone (Sidebar / TopBar / Content).
    if let Some((best, score)) = best_matching(cur, candidates, dx, dy, |c| c.zone == cur.zone && same_row(c)) {
        return Some((snap_to_shelf_start(cur, best, candidates, dx, dy), "same-zone", score));
    }

    // 3. Controlled cross-zone transitions (only to visible on-screen items):
    match (cur.zone, dx, dy) {
        // Content -> TopBar on UP (only after reaching the top of Content).
        (Zone::Content, 0, -1) => best_matching(cur, candidates, dx, dy, |c| {
            c.zone == Zone::TopBar && on_screen(c, win_w, win_h)
        })
        .map(|(c, s)| (c, "content->topbar", s)),

        // TopBar -> Content on DOWN (always land on a visible item in Content).
        (Zone::TopBar, 0, 1) => best_matching(cur, candidates, dx, dy, |c| {
            c.zone == Zone::Content && visible_in_content(c, win_w, win_h)
        })
        .map(|(c, s)| (c, "topbar->content", s)),

        // Content or TopBar -> Sidebar on LEFT.
        (Zone::Content | Zone::TopBar, -1, 0) => best_matching(cur, candidates, dx, dy, |c| {
            c.zone == Zone::Sidebar && on_screen(c, win_w, win_h)
        })
        .map(|(c, s)| (c, "->sidebar", s)),

        // Sidebar -> Content (prefer visible Content item closest in y) or TopBar on RIGHT.
        (Zone::Sidebar, 1, 0) => best_matching(cur, candidates, dx, dy, |c| {
            c.zone == Zone::Content && visible_in_content(c, win_w, win_h)
        })
        .map(|(c, s)| (c, "sidebar->content", s))
        .or_else(|| {
            best_matching(cur, candidates, dx, dy, |c| {
                c.zone == Zone::TopBar && on_screen(c, win_w, win_h)
            })
            .map(|(c, s)| (c, "sidebar->topbar", s))
        }),

        // Never jump between Sidebar and Content on UP/DOWN!
        _ => None,
    }
}

/// Adjusts each ancestor `Flickable`'s `content_x`/`content_y` so `target` sits comfortably inside
/// the visible viewport. When focusing the topmost item of a vertical `Flickable` (e.g. scrolling
/// back up to the Home hero), snaps `content_y` to `0` so the full hero banner above it is shown.
fn scroll_into_view(target: &Candidate, all: &[Candidate]) {
    const MARGIN: f32 = 24.0;
    for flick_weak in target.flickables.iter().rev() {
        let Some(flick_rc) = flick_weak.upgrade() else { continue };
        let Some(flick) = flick_rc.downcast::<Flickable>() else { continue };
        let Some(target_rc) = target.item.upgrade() else { continue };

        let pin = flick.as_pin_ref();
        let f_pos = flick_rc.map_to_window(LogicalPoint::default());
        let f_geom = flick_rc.geometry();
        let fx = f_pos.x as f32;
        let fy = f_pos.y as f32;
        let fw = f_geom.width() as f32;
        let fh = f_geom.height() as f32;

        let t_pos = target_rc.map_to_window(LogicalPoint::default());
        let t_geom = target_rc.geometry();
        let tx = t_pos.x as f32;
        let ty = t_pos.y as f32;
        let tw = t_geom.width() as f32;
        let th = t_geom.height() as f32;

        // Vertical scroll
        let content_h = pin.content_height().get();
        if content_h > fh + 1.0 {
            let cur_y = pin.content_y().get();
            // Is there any focusable item strictly above `target` inside this same Flickable?
            let has_above = all.iter().any(|c| {
                c.item != target.item
                    && c.flickables.contains(flick_weak)
                    && c.y + c.h < target.y - 4.0
            });
            let next_y = if !has_above && cur_y < -0.5 {
                0.0
            } else {
                let delta = if ty < fy + MARGIN {
                    (fy + MARGIN) - ty
                } else if ty + th > fy + fh - MARGIN {
                    (fy + fh - MARGIN) - (ty + th)
                } else {
                    0.0
                };
                if delta.abs() > 0.5 {
                    let min_y = fh - content_h;
                    (cur_y + delta).clamp(min_y, 0.0)
                } else {
                    cur_y
                }
            };
            if (next_y - cur_y).abs() > 0.5 {
                log::info!("[NAV] scroll-y: {cur_y:.0} -> {next_y:.0} (ty={ty:.0} fy={fy:.0} fh={fh:.0} top={})", !has_above);
                pin.content_y.set(LogicalLength::new(next_y));
            }
        }

        // Horizontal scroll (e.g. horizontal shelves)
        let content_w = pin.content_width().get();
        if content_w > fw + 1.0 {
            let cur_x = pin.content_x().get();
            let delta = if tx < fx + MARGIN {
                (fx + MARGIN) - tx
            } else if tx + tw > fx + fw - MARGIN {
                (fx + fw - MARGIN) - (tx + tw)
            } else {
                0.0
            };
            if delta.abs() > 0.5 {
                let min_x = fw - content_w;
                let next_x = (cur_x + delta).clamp(min_x, 0.0);
                log::info!("[NAV] scroll-x: {cur_x:.0} -> {next_x:.0} (tx={tx:.0} fx={fx:.0} fw={fw:.0})");
                pin.content_x.set(LogicalLength::new(next_x));
            }
        }
    }
}

/// Scrolls the innermost scrollable vertical `Flickable` containing `cur` by one step when there
/// is no further focusable widget in direction `dy` (`-1` up, `1` down).
fn scroll_fallback(cur: &Candidate, dy: i32) -> bool {
    const STEP: f32 = 160.0;
    for flick_weak in cur.flickables.iter().rev() {
        let Some(flick_rc) = flick_weak.upgrade() else { continue };
        let Some(flick) = flick_rc.downcast::<Flickable>() else { continue };
        let pin = flick.as_pin_ref();
        let fh = flick_rc.geometry().height() as f32;
        let content_h = pin.content_height().get();
        if content_h <= fh + 1.0 {
            continue;
        }
        let cur_y = pin.content_y().get();
        let min_y = fh - content_h;
        let next_y = (cur_y - (dy as f32) * STEP).clamp(min_y, 0.0);
        if (next_y - cur_y).abs() > 0.5 {
            log::info!("[NAV] scroll-fallback dy={dy}: {cur_y:.0} -> {next_y:.0}");
            pin.content_y.set(LogicalLength::new(next_y));
            return true;
        }
    }
    false
}
