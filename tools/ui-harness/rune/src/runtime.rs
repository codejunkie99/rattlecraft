//! The runtime: it keeps the state, builds a frame from the view and sends events to handlers.

use std::any::Any;
use std::collections::{HashMap, HashSet, VecDeque};
use std::marker::PhantomData;
use std::path::PathBuf;

use crate::clipboard::MemoryClipboard;
use crate::el::{El, PressFn};
use crate::event::{
    Drag, FileDialogResult, Key, KeyEvent, MagnifyEvent, Mods, Phase, PhysicalInput, PointerEvent, PointerKind, PointerMetrics, Tx, WheelEvent,
};
use crate::layout::Tree;
use crate::paint::{self, Options};
use crate::raster::Surface;

/// The settings of the system that a test chooses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Env {
    pub system_dark: bool,
    /// Device pixels for each logical pixel.
    pub scale: f32,
}

/// What a view function can ask while it builds a frame.
pub struct Cx<S> {
    size: (f32, f32),
    state: PhantomData<fn(&S)>,
}

impl<S> Cx<S> {
    /// The size of the window in logical pixels.
    pub fn window_size(&self) -> (f32, f32) {
        self.size
    }

    /// Replaces the setting of the system for this frame. No effect here.
    pub fn reduced_motion(&mut self, _on: bool) {}

    /// The harness has no setting of the system.
    pub fn is_reduced_motion(&self) -> bool {
        false
    }

    /// The window of a test always has the focus.
    pub fn window_focused(&self) -> bool {
        true
    }
}

type ViewFn<S> = Box<dyn Fn(&S, &mut Cx<S>) -> El>;

/// An application without a window, for tests.
pub struct Runtime<S: 'static> {
    pub state: S,
    view: ViewFn<S>,
    pub(crate) core: Core,
}

/// The part of the runtime that does not depend on the state type.
pub(crate) struct Core {
    pub size: (f32, f32),
    pub env: Env,
    pub tree: Tree,
    pub scroll: HashMap<String, f32>,
    pub pointer: Option<(f32, f32)>,
    pressed: Option<Pressed>,
    pub focus: Option<String>,
    /// The time of all frames in seconds.
    pub clock: f32,
    /// The answers for the next file dialogs.
    pub files: VecDeque<PathBuf>,
    /// The data of the pen that makes the current pointer event.
    metrics: Option<PointerMetrics>,
    /// The modifier keys that are down.
    mods: Mods,
    /// The clipboard of the system.
    clipboard: MemoryClipboard,
}

/// The element that got the last press, until the release.
struct Pressed {
    id: String,
    mods: Mods,
    start: (f32, f32),
    last: (f32, f32),
}

impl<S: 'static> Runtime<S> {
    pub fn new(state: S, view: impl Fn(&S, &mut Cx<S>) -> El + 'static, size: (f32, f32), env: Env) -> Self {
        Self {
            state,
            view: Box::new(view),
            core: Core {
                size,
                env,
                tree: Tree::empty(),
                scroll: HashMap::new(),
                pointer: None,
                pressed: None,
                focus: None,
                clock: 0.0,
                files: VecDeque::new(),
                clipboard: MemoryClipboard::default(),
                mods: Mods::default(),
                metrics: None,
            },
        }
    }

    /// Lets `dt` seconds pass, runs the view and lays out the result. True when the picture can have a change.
    pub fn frame(&mut self, dt: f64) -> bool {
        self.core.clock += dt as f32;
        let mut cx = Cx { size: self.core.size, state: PhantomData };
        let root = (self.view)(&self.state, &mut cx);
        self.core.tree = Tree::new(root, self.core.size, &mut self.core.scroll);
        true
    }

    /// The next frame must run the view, because a test changed `state` directly. The harness always runs the view.
    pub fn invalidate(&mut self) {}

    /// The center of the element with this key in the last frame.
    pub fn find(&self, key: &str) -> Option<(f32, f32)> {
        let index = self.core.tree.by_key(key)?;
        Some(self.core.tree.items[index].rect.center())
    }

    /// Changes the state in the same way as a handler.
    pub fn update(&mut self, change: impl FnOnce(&mut S, &mut Tx)) {
        let mut tx = Tx::default();
        change(&mut self.state, &mut tx);
        self.finish(tx);
    }

    /// The modifier keys that are down for the next pointer events.
    pub fn physical_input(&mut self, event: PhysicalInput) {
        let PhysicalInput::Modifiers(mods) = event;
        self.core.mods = mods;
    }

    /// Uses this clipboard as the clipboard of the system.
    pub fn use_clipboard(&mut self, clipboard: &MemoryClipboard) {
        self.core.clipboard = clipboard.clone();
    }

    /// A person drops files of another program at this point.
    pub fn drop_files(&mut self, files: Vec<PathBuf>, at: Option<(f32, f32)>) {
        let Some((x, y)) = at.or(self.core.pointer) else { return };
        // A drop target takes no pointer events, so elements above it do not hide it.
        let tree = &self.core.tree;
        let target = (0..tree.items.len()).rev().find(|&i| {
            let item = &tree.items[i];
            item.handlers.drop_files.is_some() && item.rect.contains(x, y) && !tree.is_inert(i)
        });
        let Some(index) = target else { return };
        let handlers = &self.core.tree.items[index].handlers;
        let (Some(drop), hover) = (handlers.drop_files.clone(), handlers.drop_hover.clone()) else { return };
        if let Some(hover) = &hover {
            self.call(|state, tx| hover(state, true, tx));
            self.call(|state, tx| hover(state, false, tx));
        }
        self.call(|state, tx| drop(state, &files, tx));
    }

    /// A press of a pen or of a different device. The handler gets `metrics`.
    pub fn pointer_down_with(&mut self, x: f32, y: f32, _kind: PointerKind, _pointer_id: u64, metrics: Option<PointerMetrics>) {
        self.core.metrics = metrics;
        self.pointer_down(x, y);
        self.core.metrics = None;
    }

    pub fn pointer_move_with(&mut self, x: f32, y: f32, _kind: PointerKind, _pointer_id: u64, metrics: Option<PointerMetrics>) {
        self.core.metrics = metrics;
        self.pointer_move(x, y);
        self.core.metrics = None;
    }

    pub fn pointer_up_with(&mut self, x: f32, y: f32, _kind: PointerKind, _pointer_id: u64, metrics: Option<PointerMetrics>) {
        self.core.metrics = metrics;
        self.pointer_up(x, y);
        self.core.metrics = None;
    }

    pub fn pointer_down(&mut self, x: f32, y: f32) {
        self.core.pointer = Some((x, y));
        let tree = &self.core.tree;
        // The innermost element with a handler gets the press. Its ancestors get nothing, so
        // a dialog can stop a press that would close it.
        let target = tree.hit(x, y).and_then(|hit| tree.chain(hit).find(|&i| tree.items[i].is_interactive()));
        let Some(index) = target else {
            self.core.focus = None;
            return;
        };
        let item = &tree.items[index];
        let id = item.id.clone();
        self.core.focus = item.handlers.edit.is_some().then(|| id.clone());
        self.core.pressed = Some(Pressed { id, mods: self.core.mods, start: (x, y), last: (x, y) });
        self.drag(x, y, Phase::Down, false);
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) {
        self.core.pointer = Some((x, y));
        let tree = &self.core.tree;
        let target = tree.hit(x, y).and_then(|hit| tree.chain(hit).find(|&i| tree.items[i].handlers.pointer_move.is_some()));
        if let Some(index) = target {
            let item = &tree.items[index];
            let event = PointerEvent { x: x - item.rect.x, y: y - item.rect.y };
            if let Some(handler) = item.handlers.pointer_move.clone() {
                self.call(|state, tx| handler(state, event, tx));
            }
        }
        self.drag(x, y, Phase::Move, false);
    }

    pub fn pointer_up(&mut self, x: f32, y: f32) {
        self.core.pointer = Some((x, y));
        self.drag(x, y, Phase::Up, false);
        let Some(pressed) = self.core.pressed.take() else { return };
        if let Some(handler) = self.press_handler(&pressed.id, x, y) {
            self.call(|state, tx| handler(state, tx));
        }
    }

    /// The press handler of the pressed element, if the release is on the same element.
    fn press_handler(&self, id: &str, x: f32, y: f32) -> Option<PressFn> {
        let tree = &self.core.tree;
        let index = tree.by_id(id)?;
        let released = tree.hit(x, y)?;
        if tree.chain(released).any(|i| i == index) { tree.items[index].handlers.press.clone() } else { None }
    }

    fn drag(&mut self, x: f32, y: f32, phase: Phase, cancelled: bool) {
        let metrics = self.core.metrics;
        let Some(pressed) = &mut self.core.pressed else { return };
        let (dx, dy) = (x - pressed.start.0, y - pressed.start.1);
        pressed.last = (x, y);
        let press_mods = pressed.mods;
        let tree = &self.core.tree;
        let Some(index) = tree.by_id(&pressed.id) else { return };
        let item = &tree.items[index];
        let Some(handler) = item.handlers.drag.clone() else { return };
        let mut drag = Drag { x: x - item.rect.x, y: y - item.rect.y, dx, dy, phase, clicks: 1, cancelled, metrics, press_mods };
        self.call(|state, tx| handler(state, &mut drag, tx));
    }

    fn call(&mut self, run: impl FnOnce(&mut dyn Any, &mut Tx)) {
        let mut tx = Tx { mods: self.core.mods, ..Tx::default() };
        run(&mut self.state, &mut tx);
        self.finish(tx);
    }

    /// Does what a handler asked for.
    fn finish(&mut self, mut tx: Tx) {
        loop {
            if let Some(content) = tx.clipboard_write.take() {
                self.core.clipboard.set_content(content);
            }
            if tx.file_requests.is_empty() && tx.clipboard_reads.is_empty() {
                break;
            }
            let mut next = Tx::default();
            for read in tx.clipboard_reads {
                read(&mut self.state, &self.core.clipboard.content().unwrap_or_default(), &mut next);
            }
            for request in tx.file_requests {
                let result: FileDialogResult = Ok(self.core.files.pop_front());
                request(&mut self.state, result, &mut next);
            }
            tx = next;
        }
    }

    /// Stops the current drag. The handler gets a `Phase::Up` with `cancelled() == true`.
    pub(crate) fn cancel_drag(&mut self) {
        if let Some((x, y)) = self.core.pressed.as_ref().map(|p| p.last) {
            self.drag(x, y, Phase::Up, true);
            self.core.pressed = None;
        }
    }

    /// Moves the scroll area at a position. A positive `dy` moves the content down, so it shows what is above. As in
    /// Rune, no `on_wheel` handler gets this movement. Use [`Runtime::wheel_event`] for a turn of the wheel.
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) {
        self.send_wheel(WheelEvent::new(0.0, dy).at(x, y), false);
    }

    /// Sends a turn of the wheel or a movement of two fingers. The position of the event is in the window.
    pub fn wheel_event(&mut self, event: WheelEvent) {
        self.send_wheel(event, true);
    }

    pub(crate) fn turn_wheel(&mut self, x: f32, y: f32, dy: f32) -> bool {
        self.send_wheel(WheelEvent::new(0.0, dy).at(x, y), true)
    }

    /// Sends a pinch of two fingers. The innermost element with a handler gets it first.
    pub fn magnify_event(&mut self, event: MagnifyEvent) {
        self.core.pointer = Some((event.x, event.y));
        let Some(start) = self.scroll_target(event.x, event.y) else { return };
        let chain: Vec<usize> = self.core.tree.chain(start).collect();
        for index in chain {
            let item = &self.core.tree.items[index];
            let local = event.at(event.x - item.rect.x, event.y - item.rect.y);
            if let Some(handler) = item.handlers.magnify.clone() {
                let mut used = false;
                self.call(|state, tx| used = handler(state, local, tx));
                if used {
                    return;
                }
            }
        }
    }

    /// The innermost scroll area or wheel handler that uses the event gets it. False if nothing uses it.
    fn send_wheel(&mut self, event: WheelEvent, handlers: bool) -> bool {
        let (x, y, dy) = (event.x, event.y, event.dy);
        self.core.pointer = Some((x, y));
        let tree = &self.core.tree;
        let Some(start) = self.scroll_target(x, y) else { return false };
        let chain: Vec<usize> = tree.chain(start).collect();
        for index in chain {
            let item = &self.core.tree.items[index];
            let local = event.at(x - item.rect.x, y - item.rect.y);
            if let Some(handler) = item.handlers.wheel.clone().filter(|_| handlers) {
                let mut used = false;
                self.call(|state, tx| used = handler(state, local, tx));
                if used {
                    return true;
                }
            } else if item.max_scroll() > 0.0 {
                let offset = (item.scroll - dy).clamp(0.0, item.max_scroll());
                if offset != item.scroll {
                    let id = item.id.clone();
                    self.core.scroll.insert(id, offset);
                    return true;
                }
            }
        }
        false
    }

    /// The innermost element at a position, also if it is not a target for a press.
    fn scroll_target(&self, x: f32, y: f32) -> Option<usize> {
        let tree = &self.core.tree;
        (0..tree.items.len())
            .rev()
            .find(|&i| tree.items[i].rect.contains(x, y) && !tree.is_inert(i) && tree.clip_of(i).is_none_or(|c| c.contains(x, y)))
    }

    /// Sends a key to the focused text input, and then to `on_key` if the input does not use it.
    pub(crate) fn key(&mut self, event: &KeyEvent, on_key: Option<KeyFn<S>>) -> bool {
        if self.edit_focused(event) {
            return true;
        }
        let Some(on_key) = on_key else { return false };
        let mut used = false;
        self.update(|state, tx| used = on_key(state, event, tx));
        used
    }

    fn edit_focused(&mut self, event: &KeyEvent) -> bool {
        let Some(id) = &self.core.focus else { return false };
        let Some(index) = self.core.tree.by_id(id) else { return false };
        let Some(edit) = self.core.tree.items[index].handlers.edit.clone() else { return false };
        match &event.key {
            Key::Text(t) if !event.mods.cmd && !event.mods.ctrl => {
                edit(&mut self.state).text.push_str(t);
                true
            }
            Key::Backspace => {
                edit(&mut self.state).text.pop();
                true
            }
            _ => false,
        }
    }

    /// The elements below the pointer that show their hover color.
    pub(crate) fn hovered(&self) -> HashSet<usize> {
        let tree = &self.core.tree;
        let hit = self.core.pointer.and_then(|(x, y)| tree.hit(x, y));
        hit.map(|h| tree.chain(h).collect()).unwrap_or_default()
    }

    /// Draws the last frame.
    pub(crate) fn draw(&self, draw_text: bool) -> Surface {
        let hovered = self.hovered();
        let options = Options { scale: self.core.env.scale, hovered: &hovered, draw_text };
        paint::paint(&self.core.tree, self.core.size, &options)
    }
}

pub(crate) type KeyFn<S> = fn(&mut S, &KeyEvent, &mut Tx) -> bool;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::el::{col, el, kit_seam, row, text};
    use crate::event::{Mods, TextEdit};
    use crate::style::ScrollSpec;
    use crate::{Color, FileDialogOptions};

    #[derive(Default)]
    struct State {
        log: Vec<String>,
        field: TextEdit,
        moves: Vec<(f32, f32)>,
    }

    const ENV: Env = Env { system_dark: true, scale: 1.0 };

    fn runtime(view: fn(&State, &mut Cx<State>) -> El) -> Runtime<State> {
        let mut rt = Runtime::new(State::default(), view, (200.0, 200.0), ENV);
        rt.frame(0.0);
        rt
    }

    fn logger(name: &'static str) -> impl Fn(&mut State) + 'static {
        move |s: &mut State| s.log.push(name.into())
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn only_the_innermost_handler_gets_a_press() {
        let mut rt = runtime(|_, _| {
            el().w_full().h_full().key("back").hit().on_press(logger("back")).child(
                el().key("card")
                    .size(100.0, 100.0)
                    .hit()
                    .on_press(|_: &mut State| {})
                    .child(row().key("button").size(20.0, 20.0).hit().on_press(logger("button")).child(text("x").key("label"))),
            )
        });
        click(&mut rt, "label");
        click(&mut rt, "card");
        assert_eq!(rt.state.log, ["button"]);
        rt.pointer_down(150.0, 150.0);
        rt.pointer_up(150.0, 150.0);
        assert_eq!(rt.state.log, ["button", "back"]);
        // A release on a different element is not a press.
        rt.pointer_down(10.0, 10.0);
        rt.pointer_up(150.0, 150.0);
        assert_eq!(rt.state.log.len(), 2);
    }

    #[test]
    fn a_drag_has_local_positions_and_the_distance_from_the_press() {
        let mut rt =
            runtime(|_, _| {
                el().w_full().h_full().child(el().key("pad").absolute(50.0, 40.0).size(60.0, 60.0).hit().on_drag(|s: &mut State, d: &mut Drag, _| {
                    s.log.push(format!("{:?} {} {} {} {} {}", d.phase, d.x, d.y, d.dx, d.dy, d.cancelled()))
                }))
            });
        rt.pointer_down(60.0, 50.0);
        rt.pointer_move(65.0, 52.0);
        rt.pointer_move(190.0, 52.0);
        rt.pointer_up(190.0, 53.0);
        rt.pointer_move(10.0, 10.0);
        assert_eq!(rt.state.log, ["Down 10 10 0 0 false", "Move 15 12 5 2 false", "Move 140 12 130 2 false", "Up 140 13 130 3 false"]);
        rt.state.log.clear();
        rt.pointer_down(60.0, 50.0);
        rt.cancel_drag();
        rt.pointer_up(60.0, 50.0);
        assert_eq!(rt.state.log, ["Down 10 10 0 0 false", "Up 10 10 0 0 true"]);
    }

    #[test]
    fn pointer_moves_reach_the_nearest_handler_with_local_positions() {
        let mut rt = runtime(|_, _| {
            el().w_full().h_full().child(
                el().absolute(20.0, 30.0).size(50.0, 50.0).hit().on_pointer_move_local(|s: &mut State, e: PointerEvent, _| s.moves.push((e.x, e.y))),
            )
        });
        rt.pointer_move(25.0, 36.0);
        rt.pointer_move(150.0, 150.0);
        assert_eq!(rt.state.moves, [(5.0, 6.0)]);
    }

    #[test]
    fn a_wheel_handler_can_leave_the_event_to_the_scroll_area() {
        let view: fn(&State, &mut Cx<State>) -> El = |_, _| {
            col()
                .key("area")
                .w(100.0)
                .h(100.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(el().key("a").w_full().h(150.0).on_wheel(|s: &mut State, e: WheelEvent, _| {
                    s.log.push(format!("{}", e.dy));
                    false
                }))
                .child(el().key("b").w_full().h(150.0))
        };
        let mut rt = runtime(view);
        assert!(rt.turn_wheel(50.0, 50.0, -30.0));
        rt.frame(0.0);
        assert_eq!(rt.state.log, ["-30"]);
        assert_eq!(rt.find("a"), Some((50.0, 45.0)));
        assert!(rt.turn_wheel(50.0, 50.0, -1000.0));
        rt.frame(0.0);
        assert_eq!(rt.find("b"), Some((50.0, 25.0)));
        assert!(!rt.turn_wheel(50.0, 50.0, -10.0), "the area is at its end");
    }

    #[test]
    fn two_fingers_send_both_directions_and_a_pinch_in_the_element() {
        let view: fn(&State, &mut Cx<State>) -> El = |_, _| {
            el().w_full().h_full().child(
                el().absolute(20.0, 30.0)
                    .size(100.0, 100.0)
                    .on_wheel(|s: &mut State, e: WheelEvent, _| {
                        s.log.push(format!("wheel {} {} at {} {} {}", e.dx, e.dy, e.x, e.y, e.precise));
                        true
                    })
                    .on_magnify(|s: &mut State, e: MagnifyEvent, _| {
                        s.log.push(format!("pinch {} at {} {}", e.delta, e.x, e.y));
                        true
                    }),
            )
        };
        let mut rt = runtime(view);
        rt.wheel_event(WheelEvent::new(4.0, -6.0).at(50.0, 50.0).precise(true));
        rt.magnify_event(MagnifyEvent::new(0.25).at(60.0, 70.0));
        rt.magnify_event(MagnifyEvent::new(0.25).at(150.0, 150.0));
        assert_eq!(rt.state.log, ["wheel 4 -6 at 30 20 true", "pinch 0.25 at 40 40"]);
        rt.wheel(50.0, 50.0, 10.0);
        assert_eq!(rt.state.log.len(), 2, "this function moves only scroll areas");
    }

    #[test]
    fn keys_go_to_the_focused_input_first() {
        let mut rt = runtime(|_, _| {
            col().w_full().h_full().child(kit_seam::bind_edit(el().key("field").size(100.0, 20.0).hit(), |s: &mut State| &mut s.field))
        });
        let on_key: KeyFn<State> = |s, e, _| {
            s.log.push(format!("{:?}", e.key));
            true
        };
        let press = |rt: &mut Runtime<State>, key: Key| {
            let event = KeyEvent { key, mods: Mods::default() };
            rt.key(&event, Some(on_key));
            rt.frame(0.0);
        };
        press(&mut rt, Key::Text("b".into()));
        click(&mut rt, "field");
        press(&mut rt, Key::Text("ab".into()));
        press(&mut rt, Key::Backspace);
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.field.text, "a");
        assert_eq!(rt.state.log, ["Text(\"b\")", "Enter"]);
        // A press outside removes the focus.
        rt.pointer_down(150.0, 150.0);
        press(&mut rt, Key::Text("z".into()));
        assert_eq!(rt.state.field.text, "a");
    }

    #[test]
    fn a_file_dialog_answers_with_the_prepared_path_or_with_cancel() {
        let mut rt = runtime(|_, _| {
            row().key("open").size(20.0, 20.0).hit().on_press(|_: &mut State, tx: &mut Tx| {
                tx.open_file(FileDialogOptions::default(), |s: &mut State, result, _| {
                    s.log.push(match result {
                        Ok(Some(p)) => p.display().to_string(),
                        other => format!("{other:?}"),
                    });
                });
            })
        });
        click(&mut rt, "open");
        rt.core.files.push_back("some/file.png".into());
        click(&mut rt, "open");
        assert_eq!(rt.state.log, ["Ok(None)", "some/file.png"]);
    }

    #[test]
    fn the_picture_has_the_hover_color_only_below_the_pointer() {
        let grey = Color { r: 0.2, g: 0.2, b: 0.2, a: 1.0 };
        let mut rt = Runtime::new(
            State::default(),
            move |_, _| {
                row()
                    .w_full()
                    .h_full()
                    .fill(grey)
                    .child(row().size(50.0, 200.0).fill(Color::TRANSPARENT).hover(Color::WHITE).hit())
                    .child(row().size(50.0, 200.0).hover(Color::WHITE).hit())
            },
            (200.0, 200.0),
            Env { system_dark: true, scale: 2.0 },
        );
        rt.frame(0.0);
        let before = rt.draw(true);
        assert_eq!((before.width, before.height), (400, 400));
        assert_eq!(before.pixel(20, 20), before.pixel(120, 20));
        rt.pointer_move(60.0, 10.0);
        let after = rt.draw(true);
        assert_eq!(after.pixel(20, 20), before.pixel(20, 20));
        assert_eq!(after.pixel(120, 20), [255, 255, 255]);
    }
}
