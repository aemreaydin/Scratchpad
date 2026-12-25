use super::keymap::{Backspace, Copy, Cut, Enter, EscapeAction, Paste, PasteRaw};
use super::{PopoverMode, PositionCommand, ScratchpadView};
use crate::editor_element::link_modifier_held;
use gpui_kit::{
    Bounds, ClipboardItem, Context, EntityInputHandler, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent, UTF16Selection, Window,
    px,
};
use scratchpad_core::{
    CancelReason, LineAffinity, PointerDownInput, PointerEffects, PointerTarget, Position,
    WindowDragAction,
};
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::time::Duration;

impl ScratchpadView {
    // --- Window drag & pointer gesture handlers ---

    fn build_pointer_target(&self, pt: Point<Pixels>, ctrl_held: bool) -> PointerTarget {
        let doc = self.workspace.active();
        let (region, pos, affinity) = self.last_layout.classify_point(
            pt,
            ctrl_held,
            |p| doc.footnote_ref_at(p).is_some(),
            |p| {
                doc.blocks()
                    .get(p.block)
                    .is_some_and(|b| b.link_at(p.offset).is_some())
            },
        );
        let word_range = doc.word_range_at(pos);
        let line_range = doc.block_range(pos.block);
        let doc_range = doc.doc_range();
        PointerTarget {
            region,
            pos,
            affinity,
            word_range,
            line_range,
            doc_range,
        }
    }

    pub(super) fn jump_to_footnote(
        &mut self,
        id: &str,
        origin: Position,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(def_block) = self.workspace.active().find_footnote_def(id) {
            self.last_footnote_origin = Some(origin);
            self.workspace
                .active_mut()
                .set_cursor(Position::new(def_block, 0), false);
            self.pending_scroll_to_caret = true;
            self.on_selection_changed(window, cx);
        } else {
            self.set_status(format!("Footnote [{id}] not found"), cx);
        }
    }

    fn auto_scroll_dir_for(&self, pt: Point<Pixels>) -> i8 {
        let cb = self.last_layout.canvas_bounds;
        if cb.size.height <= px(0.0) {
            return 0;
        }
        if pt.y < cb.top() {
            -1
        } else if pt.y > cb.bottom() {
            1
        } else {
            0
        }
    }

    pub fn cancel_pointer_gesture(&mut self, reason: CancelReason) {
        if matches!(
            reason,
            CancelReason::Blur | CancelReason::TabChange | CancelReason::DocMutated
        ) {
            self.hovered_link_url = None;
        }
        let effects = self.gesture.cancel(reason);
        if let Some(WindowDragAction::End) = effects.window_drag {
            self.finish_window_drag();
        }
    }

    fn sync_double_click_params(&mut self, window: &Window) {
        let dpi = (window.scale_factor().max(0.5) * 96.0).round() as u32;
        let m = scratchpad_platform::current::double_click_metrics_for_dpi(dpi);
        self.gesture
            .set_double_click_params(m.interval_ms as u64, m.width_px, m.height_px);
    }

    fn apply_pointer_effects(
        &mut self,
        effects: PointerEffects,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(action) = effects.window_drag {
            match action {
                WindowDragAction::Move {
                    grab_frac_x,
                    grab_offset_y_logical,
                } => {
                    *self.shared.pending_pos_cmd.lock() = Some(PositionCommand::DragMove {
                        grab_frac_x,
                        grab_offset_y_logical,
                    });
                    let _ = self.shared.pos_wake_tx.try_send(());
                }
                WindowDragAction::End => {
                    self.finish_window_drag();
                }
            }
        }
        if let Some(block_idx) = effects.toggle_checkbox {
            let had_marked = self.workspace.active().marked_range().is_some();
            if self
                .workspace
                .active_mut()
                .toggle_checklist_at_block(block_idx)
            {
                if self.popover == PopoverMode::Find {
                    let query = self.popover_input_state.read(cx).value().to_string();
                    self.recompute_find_matches(&query);
                }
                self.schedule_debounced_save(cx);
                window.notify_text_input_changed(&self.focus_handle);
                cx.notify();
            } else if had_marked {
                window.notify_text_input_changed(&self.focus_handle);
            }
            return;
        }
        if let Some(block_idx) = effects.open_footnote {
            let ref_info = {
                let target = self.build_pointer_target(self.last_pointer_pt, true);
                let doc = self.workspace.active();
                doc.blocks()
                    .get(block_idx)
                    .and_then(|b| b.footnote_ref_at(target.pos.offset).map(str::to_owned))
                    .map(|id| (id, target.pos))
            };
            if let Some((id, origin)) = ref_info {
                self.jump_to_footnote(&id, origin, window, cx);
            }
            return;
        }
        if let Some(block_idx) = effects.open_link {
            let url_opt = {
                let target = self.build_pointer_target(self.last_pointer_pt, true);
                let doc = self.workspace.active();
                doc.blocks()
                    .get(block_idx)
                    .and_then(|b| b.link_at(target.pos.offset).map(str::to_owned))
            };
            if let Some(url) = url_opt {
                self.shared.controller.open_external_url(&url);
            }
            return;
        }
        if let Some((anchor, head, affinity)) = effects.selection {
            let had_marked = self.workspace.active().marked_range().is_some();
            self.workspace
                .active_mut()
                .set_selection_range(anchor, head, affinity);
            if had_marked {
                window.notify_text_input_changed(&self.focus_handle);
            }
            self.on_selection_changed(window, cx);
        }
        if effects.auto_scroll_dir != 0 && self.gesture.is_selecting() && !self.auto_scroll_active {
            self.auto_scroll_active = true;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(32))
                        .await;
                    let keep_going = this
                        .update_in(cx, |view, window, cx| {
                            if !view.gesture.is_selecting() {
                                view.auto_scroll_active = false;
                                return false;
                            }
                            let dir = view.gesture.auto_scroll_dir();
                            if dir == 0 {
                                view.auto_scroll_active = false;
                                return false;
                            }
                            let max_scroll = view.last_layout.max_scroll();
                            let next = (view.scroll_y + dir as f32 * 18.0).clamp(0.0, max_scroll);
                            if (next - view.scroll_y).abs() > 0.5 {
                                view.scroll_y = next;
                                let pt = view.last_pointer_pt;
                                let target = view.build_pointer_target(pt, view.last_ctrl_held);
                                let eff = view.gesture.pointer_move(target, true, dir);
                                view.apply_pointer_effects(eff, window, cx);
                                cx.notify();
                                true
                            } else {
                                view.auto_scroll_active = false;
                                false
                            }
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
        }
    }
    pub(super) fn on_start_window_drag(
        &mut self,
        _event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let hwnd = self.shared.raw_hwnd.load(Ordering::Acquire);
        if hwnd == 0 {
            return;
        }
        let (Some((cx_px, cy_px)), Some(rect)) = (
            self.shared.controller.cursor_screen_pos(),
            self.shared.controller.window_rect(hwnd),
        ) else {
            return;
        };
        let coord_scale = scratchpad_platform::current::window_coord_scale(window.scale_factor());
        let w = rect.width.max(1) as f32;
        let grab_frac_x = ((cx_px - rect.x) as f32 / w).clamp(0.0, 1.0);
        let grab_offset_y_logical = ((cy_px - rect.y).max(0) as f32) / coord_scale;
        self.gesture
            .start_window_drag(grab_frac_x, grab_offset_y_logical);
        self.shared.is_dragging.store(true, Ordering::Release);
    }

    pub fn handle_global_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link_mod = link_modifier_held(&event.modifiers);
        let ctrl_changed = self.last_ctrl_held != link_mod;
        self.last_pointer_pt = event.position;
        self.last_ctrl_held = link_mod;
        let next_hover = {
            let doc = self.workspace.active();
            self.last_layout.link_at_point(event.position, |p| {
                doc.blocks().get(p.block).and_then(|b| b.link_at(p.offset))
            })
        };
        let hover_changed = self.hovered_link_url.as_deref() != next_hover;
        if hover_changed {
            self.hovered_link_url = next_hover.map(str::to_owned);
        }
        if self.gesture.is_idle() {
            if ctrl_changed || hover_changed {
                cx.notify();
            }
            return;
        }
        let left_pressed = event.pressed_button == Some(MouseButton::Left);
        let dir = if self.gesture.is_selecting() {
            self.auto_scroll_dir_for(event.position)
        } else {
            0
        };
        let target = self.build_pointer_target(event.position, link_mod);
        let effects = self.gesture.pointer_move(target, left_pressed, dir);
        self.apply_pointer_effects(effects, window, cx);
    }

    pub fn handle_global_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left || self.gesture.is_idle() {
            return;
        }
        let link_mod = link_modifier_held(&event.modifiers);
        self.last_pointer_pt = event.position;
        self.last_ctrl_held = link_mod;
        let target = self.build_pointer_target(event.position, link_mod);
        let effects = self.gesture.pointer_up(target.region);
        self.apply_pointer_effects(effects, window, cx);
    }

    fn finish_window_drag(&mut self) {
        self.shared.is_dragging.store(false, Ordering::Release);
        *self.shared.pending_pos_cmd.lock() = Some(PositionCommand::DragEnd);
        let _ = self.shared.pos_wake_tx.try_send(());
    }

    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_open_popover() {
            self.close_popover(window, cx);
        }
        window.focus(&self.focus_handle, cx);
        self.sync_double_click_params(window);
        let link_mod = link_modifier_held(&event.modifiers);
        self.last_pointer_pt = event.position;
        self.last_ctrl_held = link_mod;
        let target = self.build_pointer_target(event.position, link_mod);
        let scale = window.scale_factor().max(0.5);
        let x_px = (f32::from(event.position.x) * scale).round() as i32;
        let y_px = (f32::from(event.position.y) * scale).round() as i32;
        let now_ms = self.gesture_epoch.elapsed().as_millis() as u64;
        let current_anchor = self.workspace.active().selection().anchor;
        let effects = self.gesture.pointer_down(PointerDownInput {
            target,
            shift: event.modifiers.shift,
            ctrl: link_mod,
            current_anchor,
            x: x_px,
            y: y_px,
            now_ms,
        });
        self.apply_pointer_effects(effects, window, cx);
    }

    pub(super) fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta_y = match event.delta {
            ScrollDelta::Lines(p) => -p.y * 28.0,
            ScrollDelta::Pixels(p) => -f32::from(p.y),
        };
        let max_scroll = self.last_layout.max_scroll();
        self.scroll_y = (self.scroll_y + delta_y).clamp(0.0, max_scroll);
        cx.notify();
    }

    pub(super) fn handle_backspace(
        &mut self,
        _: &Backspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_open_popover() {
            return;
        }
        if self.workspace.active_mut().backspace().mutated {
            self.on_mutated(window, cx);
        }
    }

    pub(super) fn handle_edit_outcome(
        &mut self,
        outcome: scratchpad_core::EditOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if outcome.mutated {
            self.on_mutated(window, cx);
        } else if outcome.limit_exceeded {
            self.set_status("Tab reached the 16 MB limit.", cx);
        }
    }

    fn handle_ime_outcome(
        &mut self,
        had_marked: bool,
        outcome: scratchpad_core::EditOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if had_marked && !outcome.mutated {
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
        self.handle_edit_outcome(outcome, window, cx);
    }

    pub(super) fn handle_mark_outcome(
        &mut self,
        outcome: scratchpad_core::EditOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if outcome.mutated {
            self.on_mutated(window, cx);
        } else if outcome.limit_exceeded {
            self.set_status("Tab reached the 16 MB limit.", cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn handle_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_open_popover() {
            self.commit_popover(window, cx);
            return;
        }
        let outcome = self.workspace.active_mut().insert_newline();
        self.handle_edit_outcome(outcome, window, cx);
    }

    pub(super) fn handle_escape(
        &mut self,
        _: &EscapeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.gesture.is_idle() {
            self.cancel_pointer_gesture(CancelReason::Escape);
            cx.notify();
            return;
        }
        if self.has_open_popover() {
            self.close_popover(window, cx);
            return;
        }
        if self.workspace.active().marked_range().is_some() {
            self.workspace.active_mut().unmark_text();
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
            return;
        }
        if self.workspace.active_mut().collapse_selection() {
            self.on_selection_changed(window, cx);
            return;
        }
        self.dismiss_self(cx);
    }

    pub(super) fn handle_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(md) = self.workspace.active().selected_markdown() {
            self.write_clipboard(&md, cx);
        }
    }

    pub(super) fn handle_cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_open_popover() {
            return;
        }
        if let Some(md) = self.workspace.active().selected_markdown() {
            self.write_clipboard(&md, cx);
            if self.workspace.active_mut().backspace().mutated {
                self.on_mutated(window, cx);
            }
        }
    }

    pub(super) fn handle_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.has_open_popover() {
            return;
        }
        let outcome = self.workspace.active_mut().paste_plain_text(&text);
        self.handle_edit_outcome(outcome, window, cx);
    }

    pub(super) fn handle_paste_raw(
        &mut self,
        _: &PasteRaw,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.has_open_popover() {
            return;
        }
        let outcome = self.workspace.active_mut().paste_raw_text(&text);
        self.handle_edit_outcome(outcome, window, cx);
    }

    pub(super) fn write_clipboard(&self, text: &str, cx: &mut Context<Self>) {
        let hwnd = self.shared.raw_hwnd.load(Ordering::Acquire);
        if self
            .shared
            .controller
            .write_clipboard_text(hwnd, text, false)
            .is_ok()
        {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    }
}

impl EntityInputHandler for ScratchpadView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (text, actual) = self
            .workspace
            .active()
            .text_for_global_utf16_range(range_utf16);
        actual_range.replace(actual);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (range, reversed) = self.workspace.active().global_utf16_selection();
        Some(UTF16Selection { range, reversed })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace
            .active_mut()
            .set_selection_from_global_utf16(range_utf16, false);
        self.on_selection_changed(window, cx);
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let doc = self.workspace.active();
        let last = doc.blocks().len() - 1;
        let end = scratchpad_core::Position::new(last, doc.blocks()[last].text.len());
        Some(doc.pos_to_global_utf16(end))
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.workspace.active().global_utf16_marked_range()
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.active_mut().unmark_text();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_open_popover() {
            return;
        }
        let had_marked = self.workspace.active().marked_range().is_some();
        let outcome = self
            .workspace
            .active_mut()
            .replace_global_utf16_range(range_utf16, new_text);
        self.handle_ime_outcome(had_marked, outcome, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_open_popover() {
            return;
        }
        let had_marked = self.workspace.active().marked_range().is_some();
        let outcome = self
            .workspace
            .active_mut()
            .replace_and_mark_global_utf16_range(range_utf16, new_text, new_selected_range_utf16);
        self.handle_ime_outcome(had_marked, outcome, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let doc = self.workspace.active();
        let pos = doc.global_utf16_to_pos(range_utf16.start);
        let affinity = if pos == doc.selection().head {
            doc.caret_affinity()
        } else {
            LineAffinity::Downstream
        };
        self.last_layout.caret_bounds(pos, affinity)
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        if range_utf16.start == range_utf16.end {
            return self
                .bounds_for_range(range_utf16, bounds, window, cx)
                .into_iter()
                .collect();
        }
        let doc = self.workspace.active();
        let start = doc.global_utf16_to_pos(range_utf16.start);
        let end = doc.global_utf16_to_pos(range_utf16.end);
        let rects = self.last_layout.selection_rects(start, end);
        if rects.is_empty() {
            self.bounds_for_range(range_utf16, bounds, window, cx)
                .into_iter()
                .collect()
        } else {
            rects
        }
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let pos = self.last_layout.hit_test_position(point);
        Some(self.workspace.active().pos_to_global_utf16(pos))
    }
}
