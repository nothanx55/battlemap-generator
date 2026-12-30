//! Tools for the keys of scheme rooms, made for big Foundations: a colour per key number, a
//! window listing every number (find, show only, hide, renumber, swap), and a select-and-move
//! mode (move, flip, turn, copy and paste groups of keys), with its own undo.

use bm_core::scheme::{Marker, MarkerKind};
use eframe::egui::{self, pos2, vec2, Color32, Key, Modifiers, Pos2, Rect, Stroke};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MarkerMode {
    /// Click or drag to put markers; right button removes them.
    Paint,
    /// Click or box-select markers, then move, flip, turn, copy or renumber them.
    Select,
}

enum Drag {
    Band { start: Pos2 },
    Move { start: (i32, i32), last: (i32, i32), orig: Vec<Marker>, orig_sel: HashSet<(u32, u32)>, pushed: bool },
}

pub struct KeyTools {
    pub mode: MarkerMode,
    pub selected: HashSet<(u32, u32)>,
    /// Key numbers not shown on the map.
    pub hidden: HashSet<u32>,
    pub blocked_hidden: bool,
    /// Only this number is shown clearly; the rest is faded.
    pub focus: Option<u32>,
    /// The view should centre on this point (squares).
    pub fly_to: Option<(f32, f32)>,
    flash: Option<((u32, u32), f64)>,
    find_at: HashMap<u32, usize>,
    undo: Vec<Vec<Marker>>,
    redo: Vec<Vec<Marker>>,
    clipboard: Vec<Marker>,
    drag: Option<Drag>,
    band: Option<Rect>,
    from: u32,
    to: u32,
    set_number: u32,
    /// What each key number stands for (a copy of the open scheme's names; see
    /// `Scheme::key_names`).
    pub names: BTreeMap<u32, String>,
    /// Show the names beside the keys on the map.
    pub show_names: bool,
    grid_key: u32,
    grid_spacing: u32,
    grid_replace: bool,
}

impl Default for KeyTools {
    fn default() -> Self {
        Self {
            mode: MarkerMode::Paint,
            selected: HashSet::new(),
            hidden: HashSet::new(),
            blocked_hidden: false,
            focus: None,
            fly_to: None,
            flash: None,
            find_at: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            clipboard: Vec::new(),
            drag: None,
            band: None,
            from: 1,
            to: 2,
            set_number: 1,
            names: BTreeMap::new(),
            show_names: true,
            grid_key: 1,
            grid_spacing: 5,
            grid_replace: true,
        }
    }
}

/// A clearly different colour for each key number (repeating after 12).
pub fn key_color(n: u32) -> Color32 {
    const P: [(u8, u8, u8); 12] = [
        (235, 200, 70),
        (90, 170, 255),
        (110, 215, 100),
        (245, 105, 170),
        (175, 125, 255),
        (255, 145, 55),
        (70, 215, 205),
        (225, 70, 70),
        (195, 230, 80),
        (140, 150, 255),
        (255, 200, 165),
        (165, 115, 75),
    ];
    let (r, g, b) = P[(n as usize + 11) % 12];
    Color32::from_rgb(r, g, b)
}

fn text_on(c: Color32) -> Color32 {
    let l = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    if l > 140.0 { Color32::BLACK } else { Color32::WHITE }
}

/// A coloured disc with the key number, for lists.
pub fn swatch(ui: &mut egui::Ui, n: u32, priority: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 20.0), egui::Sense::click());
    let c = key_color(n);
    if priority {
        ui.painter().circle_stroke(rect.center(), 10.0, Stroke::new(2.0, Color32::WHITE));
    }
    ui.painter().circle(rect.center(), 8.5, c, Stroke::new(1.0, Color32::BLACK));
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, n.to_string(), egui::FontId::proportional(11.0), text_on(c));
    resp
}

const CLIP_HEADER: &str = "battlemap keys";

/// Copied keys as text, so they can be pasted into another room (even in another window).
fn clip_text(ms: &[Marker]) -> String {
    let mut s = String::from(CLIP_HEADER);
    for m in ms {
        let k = match m.kind {
            MarkerKind::Key => "key",
            MarkerKind::PriorityKey => "priority",
            MarkerKind::Blocked => "blocked",
        };
        s += &format!("\n{} {} {} {}", m.x, m.y, k, m.number);
    }
    s
}

fn parse_clip(t: &str) -> Option<Vec<Marker>> {
    let mut lines = t.lines();
    if lines.next()?.trim() != CLIP_HEADER {
        return None;
    }
    lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let kind = match *f.get(2)? {
                "key" => MarkerKind::Key,
                "priority" => MarkerKind::PriorityKey,
                "blocked" => MarkerKind::Blocked,
                _ => return None,
            };
            Some(Marker { x: f.first()?.parse().ok()?, y: f.get(1)?.parse().ok()?, kind, number: f.get(3)?.parse().ok()? })
        })
        .collect()
}

fn bbox(sel: &HashSet<(u32, u32)>) -> Option<(u32, u32, u32, u32)> {
    let x0 = sel.iter().map(|p| p.0).min()?;
    let x1 = sel.iter().map(|p| p.0).max()?;
    let y0 = sel.iter().map(|p| p.1).min()?;
    let y1 = sel.iter().map(|p| p.1).max()?;
    Some((x0, y0, x1, y1))
}

/// `orig` with the markers at `sel` moved to `f(position)` (None: dropped). Moved markers
/// replace whatever was at their new square. Returns the new list and the new selection.
fn transform(orig: &[Marker], sel: &HashSet<(u32, u32)>, f: impl Fn(u32, u32) -> Option<(u32, u32)>) -> (Vec<Marker>, HashSet<(u32, u32)>) {
    let moved: Vec<Marker> = orig
        .iter()
        .filter(|m| sel.contains(&(m.x, m.y)))
        .filter_map(|m| f(m.x, m.y).map(|(x, y)| Marker { x, y, ..*m }))
        .collect();
    let taken: HashSet<(u32, u32)> = moved.iter().map(|m| (m.x, m.y)).collect();
    let mut out: Vec<Marker> = orig.iter().filter(|m| !sel.contains(&(m.x, m.y)) && !taken.contains(&(m.x, m.y))).copied().collect();
    out.extend(moved);
    (out, taken)
}

impl KeyTools {
    fn shown(&self, m: &Marker) -> bool {
        match m.kind {
            MarkerKind::Blocked => !self.blocked_hidden,
            _ => !self.hidden.contains(&m.number),
        }
    }

    /// Remember the markers before a change, for undo.
    pub fn snapshot(&mut self, ms: &[Marker]) {
        self.undo.push(ms.to_vec());
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Forget the undo steps (after a change they no longer fit, such as a new room size).
    pub fn forget_undo(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub fn can_undo(&self, redo: bool) -> bool {
        if redo { !self.redo.is_empty() } else { !self.undo.is_empty() }
    }

    pub fn undo(&mut self, ms: &mut Vec<Marker>, redo: bool) -> bool {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some(prev) = from.pop() else { return false };
        to.push(std::mem::replace(ms, prev));
        self.selected.clear();
        true
    }

    /// Forget everything tied to one room (when another is opened).
    pub fn reset(&mut self) {
        let (mode, show_names, names) = (self.mode, self.show_names, std::mem::take(&mut self.names));
        *self = Self { mode, show_names, names, ..Self::default() };
    }

    /// The name given to a key number, if any.
    pub fn name(&self, n: u32) -> Option<&str> {
        self.names.get(&n).map(|s| s.trim()).filter(|s| !s.is_empty())
    }

    // ------------------------------------------------------------------ drawing

    pub fn draw(&mut self, painter: &egui::Painter, ms: &[Marker], to_screen: &dyn Fn(f32, f32) -> Pos2, z: f32) {
        let time = painter.ctx().input(|i| i.time);
        for m in ms.iter().filter(|m| self.shown(m)) {
            let r = Rect::from_min_max(to_screen(m.x as f32, m.y as f32), to_screen(m.x as f32 + 1.0, m.y as f32 + 1.0));
            let faded = self.focus.is_some_and(|f| m.kind == MarkerKind::Blocked || m.number != f);
            let a = if faded { 0.15 } else { 1.0 };
            let alpha = |c: Color32| c.gamma_multiply(a);
            match m.kind {
                MarkerKind::Blocked => {
                    // Only a cross in the middle, so what lies on the square stays visible.
                    let d = r.shrink(r.width() * 0.3);
                    let w = (z * 0.06).clamp(1.5, 3.5);
                    for (s, c) in [(w + 2.0, Color32::from_black_alpha(150)), (w, Color32::from_rgb(235, 60, 60))] {
                        let s = Stroke::new(s, alpha(c));
                        painter.line_segment([d.left_top(), d.right_bottom()], s);
                        painter.line_segment([d.right_top(), d.left_bottom()], s);
                    }
                }
                MarkerKind::Key | MarkerKind::PriorityKey => {
                    let priority = m.kind == MarkerKind::PriorityKey;
                    let fill = key_color(m.number);
                    let rad = (r.width() * 0.38).max(3.5);
                    if priority {
                        painter.circle_stroke(r.center(), rad + 2.5, Stroke::new(2.5, alpha(Color32::WHITE)));
                    }
                    painter.circle(r.center(), rad, alpha(fill), Stroke::new(1.5, alpha(Color32::BLACK)));
                    if z >= 14.0 {
                        let text = if priority { format!("!{}", m.number) } else { m.number.to_string() };
                        painter.text(r.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional((r.width() * 0.42).clamp(8.0, 22.0)), alpha(text_on(fill)));
                    }
                }
            }
            if self.selected.contains(&(m.x, m.y)) {
                // Selected: a bright ring around the marker, wide enough to see from afar.
                let rad = (r.width() * 0.5).max(7.0) + 2.0;
                painter.circle_stroke(r.center(), rad + 1.5, Stroke::new(5.0, Color32::from_black_alpha(160)));
                painter.circle_stroke(r.center(), rad + 1.5, Stroke::new(3.0, Color32::from_rgb(90, 220, 255)));
            }
        }
        // Key names above the keys, at a fixed size on screen so they stay readable when zoomed
        // out (one label per group of touching keys with the same number, so they do not pile up).
        if self.show_names && !self.names.is_empty() {
            let font = egui::FontId::proportional(12.5);
            let mut labelled: Vec<(u32, Pos2)> = Vec::new();
            for m in ms.iter().filter(|m| m.kind != MarkerKind::Blocked && self.shown(m)) {
                let Some(name) = self.name(m.number) else { continue };
                let faded = self.focus.is_some_and(|f| m.number != f);
                let c = to_screen(m.x as f32 + 0.5, m.y as f32);
                // Skip a label that would sit on top of one already drawn for the same number.
                if labelled.iter().any(|&(n, p)| n == m.number && (p - c).length() < 60.0) {
                    continue;
                }
                labelled.push((m.number, c));
                let rad = (z * 0.38).max(3.5);
                let anchor = to_screen(m.x as f32 + 0.5, m.y as f32 + 0.5) - vec2(0.0, rad + 4.0);
                let a = if faded { 0.2 } else { 1.0 };
                let galley = painter.layout_no_wrap(name.to_string(), font.clone(), Color32::WHITE.gamma_multiply(a));
                let size = galley.size();
                let rect = Rect::from_center_size(anchor - vec2(0.0, size.y * 0.5 + 2.0), size + vec2(10.0, 4.0));
                let fill = key_color(m.number);
                painter.rect(rect, 4.0, Color32::from_black_alpha(200).gamma_multiply(a), Stroke::new(1.5, fill.gamma_multiply(a)), egui::StrokeKind::Inside);
                painter.galley(rect.center() - size * 0.5, galley, Color32::WHITE.gamma_multiply(a));
            }
        }
        if let Some(b) = self.band {
            let r = Rect::from_two_pos(to_screen(b.min.x, b.min.y), to_screen(b.max.x, b.max.y));
            painter.rect(r, 0.0, Color32::from_rgba_unmultiplied(90, 220, 255, 25), Stroke::new(1.5, Color32::from_rgb(90, 220, 255)), egui::StrokeKind::Inside);
        }
        // "Find": rings closing in on the key that was looked for.
        if let Some(((x, y), t0)) = self.flash {
            let t = (time - t0) as f32;
            if t < 1.6 {
                let c = to_screen(x as f32 + 0.5, y as f32 + 0.5);
                for k in 0..2 {
                    let f = ((t * 1.4 + k as f32 * 0.5) % 1.0).clamp(0.0, 1.0);
                    let rad = z * (0.6 + 2.5 * (1.0 - f)) + 6.0;
                    painter.circle_stroke(c, rad, Stroke::new(3.0, Color32::from_rgba_unmultiplied(255, 120, 40, (230.0 * f) as u8)));
                }
                painter.ctx().request_repaint();
            } else {
                self.flash = None;
            }
        }
    }

    // ------------------------------------------------------------------ input

    /// Keyboard: Delete, arrows, Ctrl+A / C / V. `hover` is the square under the cursor.
    pub fn keys(&mut self, ui: &egui::Ui, ms: &mut Vec<Marker>, hover: Option<(i32, i32)>, (w, h): (u32, u32)) -> bool {
        // Ctrl+C / Ctrl+V arrive as copy and paste events (with the clipboard text).
        let (copy_ev, paste_ev) = ui.input(|i| {
            let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            let paste = i.events.iter().find_map(|e| match e {
                egui::Event::Paste(t) => Some(t.clone()),
                _ => None,
            });
            (copy, paste)
        });
        let (del, left, right, up, down, all, copy, paste) = ui.input_mut(|i| {
            let none = Modifiers::NONE;
            let cmd = Modifiers::COMMAND;
            (
                i.consume_key(none, Key::Delete) | i.consume_key(none, Key::Backspace),
                i.consume_key(none, Key::ArrowLeft),
                i.consume_key(none, Key::ArrowRight),
                i.consume_key(none, Key::ArrowUp),
                i.consume_key(none, Key::ArrowDown),
                i.consume_key(cmd, Key::A),
                i.consume_key(cmd, Key::C),
                i.consume_key(cmd, Key::V),
            )
        });
        let mut changed = false;
        if all {
            self.selected = ms.iter().filter(|m| self.shown(m)).map(|m| (m.x, m.y)).collect();
        }
        if copy || copy_ev {
            self.copy(ms);
            if !self.clipboard.is_empty() {
                ui.ctx().copy_text(clip_text(&self.clipboard));
            }
        }
        if let Some(t) = &paste_ev {
            if let Some(c) = parse_clip(t) {
                self.clipboard = c;
            }
        }
        let paste = paste || paste_ev.is_some();
        if del && !self.selected.is_empty() {
            self.snapshot(ms);
            let sel = std::mem::take(&mut self.selected);
            ms.retain(|m| !sel.contains(&(m.x, m.y)));
            changed = true;
        }
        let (dx, dy) = (right as i32 - left as i32, down as i32 - up as i32);
        if (dx, dy) != (0, 0) && !self.selected.is_empty() {
            changed |= self.shift_selection(ms, dx, dy, (w, h));
        }
        if paste {
            if let Some((hx, hy)) = hover {
                changed |= self.paste(ms, hx, hy, (w, h));
            }
        }
        changed
    }

    fn copy(&mut self, ms: &[Marker]) {
        if let Some((x0, y0, _, _)) = bbox(&self.selected) {
            self.clipboard = ms.iter().filter(|m| self.selected.contains(&(m.x, m.y))).map(|m| Marker { x: m.x - x0, y: m.y - y0, ..*m }).collect();
        }
    }

    fn paste(&mut self, ms: &mut Vec<Marker>, hx: i32, hy: i32, (w, h): (u32, u32)) -> bool {
        if self.clipboard.is_empty() {
            return false;
        }
        self.snapshot(ms);
        let placed: Vec<Marker> = self
            .clipboard
            .iter()
            .filter_map(|m| {
                let (x, y) = (hx + m.x as i32, hy + m.y as i32);
                (x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h).then(|| Marker { x: x as u32, y: y as u32, ..*m })
            })
            .collect();
        let taken: HashSet<(u32, u32)> = placed.iter().map(|m| (m.x, m.y)).collect();
        ms.retain(|m| !taken.contains(&(m.x, m.y)));
        ms.extend(placed);
        self.selected = taken;
        true
    }

    fn shift_selection(&mut self, ms: &mut Vec<Marker>, dx: i32, dy: i32, (w, h): (u32, u32)) -> bool {
        let Some((x0, y0, x1, y1)) = bbox(&self.selected) else { return false };
        let dx = dx.clamp(-(x0 as i32), w as i32 - 1 - x1 as i32);
        let dy = dy.clamp(-(y0 as i32), h as i32 - 1 - y1 as i32);
        if (dx, dy) == (0, 0) {
            return false;
        }
        self.snapshot(ms);
        let (out, sel) = transform(ms, &self.selected, |x, y| Some(((x as i32 + dx) as u32, (y as i32 + dy) as u32)));
        *ms = out;
        self.selected = sel;
        true
    }

    /// Mouse in Select mode. `p` = pointer in squares; `active` = over the map and free to act.
    #[allow(clippy::too_many_arguments)]
    pub fn select_input(&mut self, ms: &mut Vec<Marker>, p: Pos2, active: bool, pressed: bool, down: bool, right_pressed: bool, shift: bool, (w, h): (u32, u32)) -> bool {
        let sq = (p.x.floor() as i32, p.y.floor() as i32);
        let mut changed = false;
        if pressed && active {
            let at = ms.iter().find(|m| (m.x as i32, m.y as i32) == sq && self.shown(m)).map(|m| (m.x, m.y));
            match at {
                Some(k) if shift => {
                    if !self.selected.remove(&k) {
                        self.selected.insert(k);
                    }
                }
                Some(k) => {
                    if !self.selected.contains(&k) {
                        self.selected.clear();
                        self.selected.insert(k);
                    }
                    self.drag = Some(Drag::Move { start: sq, last: sq, orig: ms.clone(), orig_sel: self.selected.clone(), pushed: false });
                }
                None => {
                    if !shift {
                        self.selected.clear();
                    }
                    self.drag = Some(Drag::Band { start: p });
                }
            }
        }
        if right_pressed && active {
            self.selected.clear();
        }
        if down {
            match &mut self.drag {
                Some(Drag::Move { start, last, orig, orig_sel, pushed }) if sq != *last => {
                    *last = sq;
                    if let Some((x0, y0, x1, y1)) = bbox(orig_sel) {
                        let dx = (sq.0 - start.0).clamp(-(x0 as i32), w as i32 - 1 - x1 as i32);
                        let dy = (sq.1 - start.1).clamp(-(y0 as i32), h as i32 - 1 - y1 as i32);
                        let (out, sel) = transform(orig, orig_sel, |x, y| Some(((x as i32 + dx) as u32, (y as i32 + dy) as u32)));
                        if !*pushed && (dx, dy) != (0, 0) {
                            *pushed = true;
                            self.undo.push(orig.clone());
                            self.redo.clear();
                        }
                        *ms = out;
                        self.selected = sel;
                        changed = true;
                    }
                }
                Some(Drag::Band { start }) => self.band = Some(Rect::from_two_pos(*start, p)),
                _ => {}
            }
        } else {
            if let (Some(Drag::Band { .. }), Some(b)) = (&self.drag, self.band) {
                let inside: Vec<(u32, u32)> = ms
                    .iter()
                    .filter(|m| self.shown(m) && b.contains(pos2(m.x as f32 + 0.5, m.y as f32 + 0.5)))
                    .map(|m| (m.x, m.y))
                    .collect();
                self.selected.extend(inside);
            }
            self.drag = None;
            self.band = None;
        }
        changed
    }

    // ------------------------------------------------------------------ window

    /// The "Keys" window. Returns true if markers changed.
    #[allow(clippy::too_many_arguments)]
    pub fn window(&mut self, ctx: &egui::Context, frame: egui::Frame, ms: &mut Vec<Marker>, paint_number: &mut u32, paint_kind: &mut MarkerKind, (w, h): (u32, u32), in_room: &dyn Fn(u32, u32) -> bool) -> bool {
        let mut changed = false;
        let now = ctx.input(|i| i.time);
        // number -> (normal, priority, positions sorted by row then column)
        let mut numbers: BTreeMap<u32, (usize, usize, Vec<(u32, u32)>)> = BTreeMap::new();
        let mut blocked = 0;
        for m in ms.iter() {
            match m.kind {
                MarkerKind::Blocked => blocked += 1,
                k => {
                    let e = numbers.entry(m.number).or_default();
                    if k == MarkerKind::PriorityKey { e.1 += 1 } else { e.0 += 1 }
                    e.2.push((m.x, m.y));
                }
            }
        }
        for e in numbers.values_mut() {
            e.2.sort_by_key(|&(x, y)| (y, x));
        }
        let screen = ctx.content_rect();
        egui::Window::new("Keys in this room")
            .frame(frame)
            .resizable(false)
            .default_pos(pos2(screen.min.x + 10.0, 290.0))
            .show(ctx, |ui| {
                ui.set_width(372.0);
                ui.label(egui::RichText::new("Click a key to paint with it · give it a name to remember what it is for").small().weak());
                // Every number used, named, or being painted with.
                let mut rows: Vec<u32> = numbers.keys().copied().collect();
                rows.extend(self.names.iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, _)| *k));
                if *paint_kind != MarkerKind::Blocked {
                    rows.push(*paint_number);
                }
                rows.sort_unstable();
                rows.dedup();
                let painting = (*paint_kind != MarkerKind::Blocked && self.mode == MarkerMode::Paint).then_some(*paint_number);
                let accent = Color32::from_rgb(90, 220, 255);
                egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                    for &n in &rows {
                        let (normal, prio, pos) = numbers.get(&n).map_or((0, 0, &[][..]), |(a, b, p)| (*a, *b, p.as_slice()));
                        let current = painting == Some(n);
                        let row = egui::Frame::new()
                            .fill(if current { Color32::from_rgba_unmultiplied(90, 220, 255, 28) } else { Color32::from_white_alpha(6) })
                            .stroke(if current { Stroke::new(1.5, accent) } else { Stroke::NONE })
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(6, 3));
                        row.show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if swatch(ui, n, prio > 0 && normal == 0).on_hover_text("Paint with this key").clicked() {
                                    *paint_number = n;
                                    if *paint_kind == MarkerKind::Blocked {
                                        *paint_kind = MarkerKind::Key;
                                    }
                                    self.mode = MarkerMode::Paint;
                                }
                                let name = self.names.entry(n).or_default();
                                ui.add(egui::TextEdit::singleline(name).hint_text("name").desired_width(118.0))
                                    .on_hover_text("What this key is for; shared by every room of the scheme");
                                if self.names.get(&n).is_some_and(|v| v.is_empty()) {
                                    self.names.remove(&n);
                                }
                                let count = match (normal, prio) {
                                    (0, 0) => egui::RichText::new("none").weak(),
                                    (a, 0) => egui::RichText::new(format!("× {a}")).strong(),
                                    (a, p) => egui::RichText::new(format!("× {a} + {p}!")).strong(),
                                };
                                let c = ui.add_sized(vec2(64.0, 18.0), egui::Label::new(count));
                                if prio > 0 {
                                    c.on_hover_text(format!("{normal} keys and {prio} priority keys (filled first)"));
                                }
                                let only = self.focus == Some(n);
                                if ui.selectable_label(only, "Only").on_hover_text("Fade all other keys").clicked() {
                                    self.focus = if only { None } else { Some(n) };
                                    self.hidden.remove(&n);
                                }
                                let hidden = self.hidden.contains(&n);
                                if ui.selectable_label(hidden, "Hide").on_hover_text("Do not show these keys on the map").clicked() {
                                    if hidden { self.hidden.remove(&n); } else { self.hidden.insert(n); }
                                }
                                if ui.add_enabled(!pos.is_empty(), egui::Button::new("Find").small()).on_hover_text("Jump to the next one").clicked() {
                                    let i = self.find_at.get(&n).map_or(0, |i| (i + 1) % pos.len());
                                    let (x, y) = pos[i];
                                    self.find_at.insert(n, i);
                                    self.fly_to = Some((x as f32 + 0.5, y as f32 + 0.5));
                                    self.flash = Some(((x, y), now));
                                }
                            });
                        });
                        ui.add_space(2.0);
                    }
                    let bf = egui::Frame::new()
                        .fill(if *paint_kind == MarkerKind::Blocked { Color32::from_rgba_unmultiplied(235, 60, 60, 30) } else { Color32::from_white_alpha(6) })
                        .stroke(if *paint_kind == MarkerKind::Blocked { Stroke::new(1.5, Color32::from_rgb(235, 60, 60)) } else { Stroke::NONE })
                        .corner_radius(5.0)
                        .inner_margin(egui::Margin::symmetric(6, 3));
                    bf.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 20.0), egui::Sense::click());
                            let d = rect.shrink2(vec2(7.0, 5.0));
                            let st = Stroke::new(2.0, Color32::from_rgb(235, 60, 60));
                            ui.painter().line_segment([d.left_top(), d.right_bottom()], st);
                            ui.painter().line_segment([d.right_top(), d.left_bottom()], st);
                            if resp.on_hover_text("Paint blocked squares").clicked() {
                                *paint_kind = MarkerKind::Blocked;
                                self.mode = MarkerMode::Paint;
                            }
                            ui.add_sized(vec2(118.0, 18.0), egui::Label::new("Blocked"));
                            ui.add_sized(vec2(64.0, 18.0), egui::Label::new(egui::RichText::new(format!("× {blocked}")).strong()));
                            ui.add_space(36.0);
                            ui.toggle_value(&mut self.blocked_hidden, "Hide");
                        });
                    });
                });
                ui.checkbox(&mut self.show_names, "Show key names on the map");

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Key grid").strong());
                    ui.label("key");
                    ui.add(egui::DragValue::new(&mut self.grid_key).range(1..=99));
                    ui.label("every");
                    ui.add(egui::DragValue::new(&mut self.grid_spacing).range(1..=50).suffix(" sq"));
                    let fill = ui.button("Fill").on_hover_text(
                        "As in Floorplan Generator: divides the room into tiles of this size and puts the key in the \
                         middle of each tile (only on squares that are part of the room). Good for Foundations.",
                    );
                    if fill.clicked() {
                        self.snapshot(ms);
                        let (k, sp) = (self.grid_key, self.grid_spacing.max(1));
                        if self.grid_replace {
                            ms.retain(|m| m.kind == MarkerKind::Blocked || m.number != k);
                        }
                        let mut ty = 0;
                        while ty + sp <= h || (ty == 0 && sp > h) {
                            let mut tx = 0;
                            while tx + sp <= w || (tx == 0 && sp > w) {
                                let (x, y) = ((tx + sp / 2).min(w - 1), (ty + sp / 2).min(h - 1));
                                if in_room(x, y) {
                                    ms.retain(|m| (m.x, m.y) != (x, y));
                                    ms.push(Marker { x, y, kind: MarkerKind::Key, number: k });
                                }
                                tx += sp;
                            }
                            ty += sp;
                        }
                        changed = true;
                    }
                });
                ui.checkbox(&mut self.grid_replace, egui::RichText::new("Remove this key's other markers first").small());
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("All keys");
                    ui.add(egui::DragValue::new(&mut self.from).range(1..=99));
                    ui.label("become");
                    ui.add(egui::DragValue::new(&mut self.to).range(1..=99));
                    if ui.button("Change").on_hover_text("Renumber every key with the first number").clicked() {
                        self.snapshot(ms);
                        for m in ms.iter_mut().filter(|m| m.kind != MarkerKind::Blocked && m.number == self.from) {
                            m.number = self.to;
                        }
                        changed = true;
                    }
                    if ui.button("Swap").on_hover_text("The two numbers trade places everywhere").clicked() {
                        self.snapshot(ms);
                        for m in ms.iter_mut().filter(|m| m.kind != MarkerKind::Blocked) {
                            if m.number == self.from { m.number = self.to } else if m.number == self.to { m.number = self.from }
                        }
                        changed = true;
                    }
                });

                ui.separator();
                if self.selected.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "Select & move: click a key or drag a box around several (Shift adds), then drag them, \
                             use the arrow keys, or the buttons that appear here. Ctrl+C / Ctrl+V copy and paste \
                             them at the cursor.",
                        )
                        .small()
                        .weak(),
                    );
                    if self.mode != MarkerMode::Select && ui.button("Select & move").clicked() {
                        self.mode = MarkerMode::Select;
                    }
                } else {
                    ui.label(egui::RichText::new(format!("{} selected", self.selected.len())).strong());
                    let sel = self.selected.clone();
                    ui.horizontal(|ui| {
                        ui.label("Number");
                        ui.add(egui::DragValue::new(&mut self.set_number).range(1..=99));
                        if ui.button("Set").clicked() {
                            self.snapshot(ms);
                            for m in ms.iter_mut().filter(|m| m.kind != MarkerKind::Blocked && sel.contains(&(m.x, m.y))) {
                                m.number = self.set_number;
                            }
                            changed = true;
                        }
                        if ui.button("Priority").on_hover_text("Filled before all other sockets").clicked() {
                            self.snapshot(ms);
                            for m in ms.iter_mut().filter(|m| m.kind == MarkerKind::Key && sel.contains(&(m.x, m.y))) {
                                m.kind = MarkerKind::PriorityKey;
                            }
                            changed = true;
                        }
                        if ui.button("Normal").clicked() {
                            self.snapshot(ms);
                            for m in ms.iter_mut().filter(|m| m.kind == MarkerKind::PriorityKey && sel.contains(&(m.x, m.y))) {
                                m.kind = MarkerKind::Key;
                            }
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        let Some((x0, y0, x1, y1)) = bbox(&sel) else { return };
                        let inside = |x: i64, y: i64| (x >= 0 && y >= 0 && x < w as i64 && y < h as i64).then_some((x as u32, y as u32));
                        let mut apply = |this: &mut Self, f: &dyn Fn(u32, u32) -> Option<(u32, u32)>| {
                            this.snapshot(ms);
                            let (out, s) = transform(ms, &sel, f);
                            *ms = out;
                            this.selected = s;
                            changed = true;
                        };
                        if ui.button("Flip left-right").clicked() {
                            apply(self, &|x, y| inside((x0 + x1) as i64 - x as i64, y as i64));
                        }
                        if ui.button("Flip top-bottom").clicked() {
                            apply(self, &|x, y| inside(x as i64, (y0 + y1) as i64 - y as i64));
                        }
                        if ui.button("Turn").on_hover_text("A quarter turn clockwise").clicked() {
                            apply(self, &|x, y| inside(x0 as i64 + (y1 - y) as i64, y0 as i64 + (x - x0) as i64));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Copy").on_hover_text("Ctrl+C; Ctrl+V pastes at the cursor, also in another room").clicked() {
                            self.copy(ms);
                            ctx.copy_text(clip_text(&self.clipboard));
                        }
                        if ui.button("Delete").clicked() {
                            self.snapshot(ms);
                            ms.retain(|m| !sel.contains(&(m.x, m.y)));
                            self.selected.clear();
                            changed = true;
                        }
                        if ui.button("Select none").clicked() {
                            self.selected.clear();
                        }
                    });
                }
            });
        // Drop selections of markers that no longer exist.
        if changed {
            let present: HashSet<(u32, u32)> = ms.iter().map(|m| (m.x, m.y)).collect();
            self.selected.retain(|p| present.contains(p));
        }
        changed
    }
}
