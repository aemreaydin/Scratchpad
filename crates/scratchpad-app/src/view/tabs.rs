use super::{PopoverMode, ScratchpadView};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, accesskit, div,
    prelude::FluentBuilder as _, rems,
};
use scratchpad_core::{ApplyLinkOutcome, CancelReason, TabId};

impl ScratchpadView {
    pub fn has_open_popover(&self) -> bool {
        self.popover != PopoverMode::None
    }

    pub(super) fn open_popover(
        &mut self,
        mode: PopoverMode,
        initial: String,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popover = mode;
        self.find_matches.clear();
        self.active_find_index = 0;
        self.popover_input_state.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(initial, window, cx);
            if mode == PopoverMode::RenameTab {
                input.select_all(window, cx);
            }
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn close_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = PopoverMode::None;
        self.find_matches.clear();
        self.active_find_index = 0;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn commit_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_value = self.popover_input_state.read(cx).value().to_string();
        match self.popover {
            PopoverMode::Find => {
                self.recompute_find_matches(&current_value);
                if !self.find_matches.is_empty() {
                    self.active_find_index = (self.active_find_index + 1) % self.find_matches.len();
                    self.jump_to_active_find(window, cx);
                }
            }
            PopoverMode::Link => {
                let url = current_value.trim().to_owned();
                self.close_popover(window, cx);
                match self.workspace.active_mut().apply_link_checked(&url) {
                    ApplyLinkOutcome::Applied => self.on_mutated(window, cx),
                    ApplyLinkOutcome::InvalidUrl => {
                        self.set_status("Use an http://, https://, or mailto: link.", cx);
                    }
                    ApplyLinkOutcome::NotAllowedInContext => {
                        self.set_status(
                            "Links can't be added inside code or horizontal rules.",
                            cx,
                        );
                    }
                    ApplyLinkOutcome::LimitExceeded => {
                        self.set_status("Tab reached the 16 MB limit.", cx);
                    }
                }
            }
            PopoverMode::RenameTab => {
                self.close_popover(window, cx);
                self.commit_rename_tab(&current_value, cx);
            }
            PopoverMode::None => {}
        }
    }

    pub(super) fn recompute_find_matches(&mut self, query: &str) {
        self.find_matches = self.workspace.active().find_matches(query);
        if self.active_find_index >= self.find_matches.len() {
            self.active_find_index = 0;
        }
    }

    pub(super) fn jump_to_active_find(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(m) = self.find_matches.get(self.active_find_index).cloned() {
            let doc = self.workspace.active_mut();
            doc.set_cursor(
                scratchpad_core::Position::new(m.block, m.range.start),
                false,
            );
            doc.set_cursor(scratchpad_core::Position::new(m.block, m.range.end), true);
            self.on_selection_changed(window, cx);
        }
    }

    pub(super) fn switch_to_tab_by_id(
        &mut self,
        id: &TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = (0..self.workspace.tab_count()).find(|&i| {
            self.workspace
                .tab(i)
                .is_some_and(|t| t.id.as_str() == id.as_str())
        }) {
            self.switch_to_tab(ix, window, cx);
        }
    }

    fn reset_view_for_tab_transition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_popover = self.popover != PopoverMode::None;
        self.scroll_y = 0.0;
        self.last_footnote_origin = None;
        self.popover = PopoverMode::None;
        self.find_matches.clear();
        if had_popover {
            window.focus(&self.focus_handle, cx);
        }
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub(super) fn switch_to_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.workspace.tab_count() {
            return;
        }
        self.cancel_pointer_gesture(CancelReason::TabChange);
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let old_id = self.workspace.active_tab_id().as_str().to_owned();
        let old_md = self.workspace.active().to_markdown();
        if self.workspace.switch_tab(ix) {
            let new_id = self.workspace.active_tab_id().as_str().to_owned();
            let tab_gen = self.shared.next_tab_save_gen(&old_id);
            let active_gen = self.shared.next_active_tab_save_gen();
            *self.shared.active_tab_id.lock() = new_id.clone();
            self.metadata = self.shared.snapshot_metadata();
            let meta = self.metadata.clone();
            let save_gen = self.shared.next_meta_save_gen();
            let shared = self.shared.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = shared.commit_tab_ordered(&old_id, &old_md, tab_gen);
                    {
                        let mut guard = shared.storage.lock();
                        if shared.is_latest_active_tab_gen(active_gen) {
                            let _ = guard.set_active_tab(&new_id);
                        }
                    }
                    shared.save_metadata_ordered(&meta, save_gen);
                })
                .detach();
            self.tab_strip_scroll.scroll_to_item(ix);
            self.set_status(self.workspace.tab_title(ix), cx);
            self.reset_view_for_tab_transition(window, cx);
        }
    }

    pub(super) fn create_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pointer_gesture(CancelReason::TabChange);
        self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
        let old_id = self.workspace.active_tab_id().as_str().to_owned();
        let old_md = self.workspace.active().to_markdown();
        let rec = {
            let _ = self.shared.next_tab_save_gen(&old_id);
            let _ = self.shared.next_active_tab_save_gen();
            let mut store = self.shared.storage.lock();
            let _ = store.commit_tab(&old_id, &old_md);
            store.create_tab(None, "", true)
        };
        match rec {
            Ok(new_rec) => {
                self.shared.notify_sync_local_write();
                if let Some(new_ix) =
                    self.workspace
                        .create_tab(TabId(new_rec.id), new_rec.title, "", true)
                {
                    self.persist_metadata_bg(cx);
                    self.tab_strip_scroll.scroll_to_item(new_ix);
                    self.reset_view_for_tab_transition(window, cx);
                }
            }
            Err(err) => {
                self.set_status(format!("Couldn't create tab: {err}"), cx);
            }
        }
    }

    pub(super) fn close_tab_by_id(
        &mut self,
        id: &TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = (0..self.workspace.tab_count()).find(|&i| {
            self.workspace
                .tab(i)
                .is_some_and(|t| t.id.as_str() == id.as_str())
        }) {
            self.close_tab_at(ix, window, cx);
        }
    }

    pub(super) fn close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.workspace.tab(ix) else {
            return;
        };
        let closing_id = entry.id.as_str().to_owned();
        let active_id = self.workspace.active_tab_id().as_str().to_owned();
        let closing_active = closing_id == active_id;
        let active_md = (!closing_active).then(|| self.workspace.active().to_markdown());
        self.cancel_pointer_gesture(CancelReason::TabChange);
        if closing_active {
            self.pending_save_generation = self.pending_save_generation.wrapping_add(1);
            let _ = self.shared.next_tab_save_gen(&closing_id);
        } else {
            let _ = self.shared.next_tab_save_gen(&active_id);
        }
        let res = {
            let _ = self.shared.next_active_tab_save_gen();
            let _ = self.shared.next_reorder_save_gen();
            let mut store = self.shared.storage.lock();
            if let Some(ref md) = active_md {
                let _ = store.commit_tab(&active_id, md);
            }
            store.close_tab(&closing_id, true)
        };
        match res {
            Ok((_next_active, replacement)) => {
                self.shared.notify_sync_local_write();
                self.clear_conflict_for_closed_tab(&closing_id);
                let repl_id = replacement
                    .as_ref()
                    .map(|r| TabId(r.id.clone()))
                    .unwrap_or_else(|| TabId::from_seq(1));
                if self.workspace.close_tab(ix, repl_id).is_some() {
                    self.persist_metadata_bg(cx);
                    let active_ix = self.workspace.active_tab_index();
                    self.tab_strip_scroll.scroll_to_item(active_ix);
                    self.reset_view_for_tab_transition(window, cx);
                }
            }
            Err(err) => {
                self.set_status(format!("Couldn't close tab: {err}"), cx);
            }
        }
    }

    pub(super) fn move_active_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.workspace.tab_count();
        if len <= 1 {
            return;
        }
        let from = self.workspace.active_tab_index();
        let to = (from as isize + delta).clamp(0, len as isize - 1) as usize;
        if self.workspace.move_tab(from, to) {
            self.tab_manifest_dirty = true;
            let ordered: Vec<String> = self
                .workspace
                .ordered_ids()
                .into_iter()
                .map(|id| id.0)
                .collect();
            let active_id = self.workspace.active_tab_id().as_str().to_owned();
            let reorder_gen = self.shared.next_reorder_save_gen();
            let shared = self.shared.clone();
            cx.background_executor()
                .spawn(async move {
                    let mut guard = shared.storage.lock();
                    if shared.is_latest_reorder_gen(reorder_gen)
                        && guard.reorder_tabs(&ordered, &active_id).is_ok()
                    {
                        drop(guard);
                        shared.notify_sync_local_write();
                    }
                })
                .detach();
            self.tab_strip_scroll.scroll_to_item(to);
            cx.notify();
        }
    }

    fn commit_rename_tab(&mut self, raw: &str, cx: &mut Context<Self>) {
        let ix = self.workspace.active_tab_index();
        let title_opt = (!raw.trim().is_empty()).then(|| raw.trim().to_owned());
        self.workspace.rename_tab(ix, title_opt.clone());
        self.tab_manifest_dirty = true;
        let id = self.workspace.active_tab_id().as_str().to_owned();
        let rename_gen = self.shared.next_rename_save_gen(&id);
        let shared = self.shared.clone();
        cx.background_executor()
            .spawn(async move {
                let mut guard = shared.storage.lock();
                if shared.is_latest_rename_gen(&id, rename_gen)
                    && guard.rename_tab(&id, title_opt).is_ok()
                {
                    drop(guard);
                    shared.notify_sync_local_write();
                }
            })
            .detach();
        self.set_status(self.workspace.tab_title(ix), cx);
        cx.notify();
    }

    pub(super) fn render_popover(
        &self,
        border_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (id, icon, aria_label, role, suffix_text) = match self.popover {
            PopoverMode::None => return None,
            PopoverMode::Find => {
                let total = self.find_matches.len();
                let cur = if total == 0 {
                    0
                } else {
                    self.active_find_index + 1
                };
                (
                    "popover-find",
                    gpui_kit::assets::IconName::Search,
                    "Find in tab",
                    accesskit::Role::Search,
                    Some(format!("{cur}/{total}")),
                )
            }
            PopoverMode::Link => (
                "popover-link",
                gpui_kit::assets::IconName::Link,
                "Link URL",
                accesskit::Role::Dialog,
                None,
            ),
            PopoverMode::RenameTab => (
                "popover-rename-tab",
                gpui_kit::assets::IconName::Pencil,
                "Rename tab",
                accesskit::Role::Dialog,
                None,
            ),
        };

        let close_btn = Button::new("popover-close-btn")
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip("Close (Esc)")
            .accessibility_label("Close")
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_popover(window, cx);
            }));

        Some(
            h_flex()
                .id(id)
                .test_support()
                .role(role)
                .aria_label(aria_label)
                .key_context("ScratchpadPopover")
                .on_action(cx.listener(Self::handle_escape))
                .max_w_full()
                .min_w_0()
                .w(rems(18.0))
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .bg(cx.theme().popover)
                .border(border_width)
                .border_color(cx.theme().ring)
                .rounded(cx.theme().radius)
                .shadow_sm()
                .child(
                    Input::new(&self.popover_input_state)
                        .id("popover-input")
                        .xsmall()
                        .appearance(false)
                        .prefix(
                            Icon::new(icon)
                                .xsmall()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .aria_label(aria_label)
                        .flex_1()
                        .min_w_0(),
                )
                .when_some(suffix_text, |el, count| {
                    el.child(
                        div()
                            .id("find-match-count")
                            .test_support()
                            .role(accesskit::Role::Status)
                            .aria_label(format!("Match {count}"))
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(count),
                    )
                })
                .child(close_btn),
        )
    }
}
