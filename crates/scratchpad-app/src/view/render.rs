use super::keymap::*;
use super::{PopoverMode, ScratchpadView};
use crate::editor_element::{EditorTypography, WysiwygEditorElement};
use crate::settings_view::SettingsSection;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use gpui_kit::{
    Context, Focusable as _, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, accesskit, div, prelude::FluentBuilder as _, px, rems,
};
use scratchpad_core::{BlockKind, CancelReason, InlineMarks, TabId};
use scratchpad_platform::{
    APP_BAR_GAP_LOGICAL, APP_BAR_GROUP_GAP_LOGICAL, DRAG_BAR_HEIGHT_LOGICAL,
    DRAG_GRIP_WIDTH_LOGICAL, EDITOR_PAD_BOTTOM_LOGICAL, EDITOR_PAD_TOP_LOGICAL,
    MICRO_FOOTER_HEIGHT_LOGICAL,
};
use std::sync::atomic::Ordering;

impl Render for ScratchpadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shared.render_count.fetch_add(1, Ordering::SeqCst);
        self.shared
            .last_render_qpc
            .store(scratchpad_platform::current::qpc_now(), Ordering::SeqCst);

        let popover_focused = self.has_open_popover()
            && self
                .popover_input_state
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        let is_focused = self.focus_handle.contains_focused(window, cx) || popover_focused;
        let is_hc = self.high_contrast || self.theme.id.is_high_contrast();
        let border_color = if is_focused {
            cx.theme().ring
        } else {
            cx.theme().border
        };
        let border_width = if is_hc { px(2.0) } else { px(1.0) };
        let corner_radius = self
            .shared
            .controller
            .window_corner_radius(self.shared.raw_hwnd.load(Ordering::Acquire));
        let typography = EditorTypography::from(&self.metadata.settings);
        let spacing = self.spacing;
        let mod_label = primary_mod_label();

        let active_ix = self.workspace.active_tab_index();
        let tab_count = self.workspace.tab_count();
        let pinned = self.pinned;
        let show_pinned_pill = pinned
            && self.hovered_link_url.is_none()
            && self.workspace.active().link_at_caret().is_none()
            && self.status_pill.is_none();
        let status_text = self.effective_footer_text();

        let mut tab_bar = TabBar::new("workspace-tab-list")
            .underline()
            .xsmall()
            .selected_index(active_ix)
            .track_scroll(&self.tab_strip_scroll)
            .flex_initial()
            .min_w_0()
            .h_full()
            .max_width(rems(8.5).to_pixels(window.rem_size()));

        for ix in 0..tab_count {
            let is_active = ix == active_ix;
            let tab_id = self
                .workspace
                .tab(ix)
                .map(|t| t.id.clone())
                .unwrap_or_else(|| TabId::from_seq(ix as u64 + 1));
            let tab_id_click = tab_id.clone();
            let tab_id_close = tab_id.clone();
            let full_title = self.workspace.tab_title(ix);
            let tab_label = self.workspace.tab_label(ix, 24);
            let occupied = self.workspace.tab_occupied(ix);
            let a11y_label = if occupied {
                full_title.clone()
            } else {
                format!("{full_title}, empty")
            };
            let ent_click = cx.entity().clone();
            let ent_close = cx.entity().clone();

            let mut tab = Tab::new().label(tab_label).aria_label(a11y_label).on_click(
                move |event, window, cx| {
                    ent_click.update(cx, |view, cx| {
                        if event.click_count() >= 2
                            && view.workspace.active_tab_id().as_str() == tab_id_click.as_str()
                        {
                            let cur_ix = view.workspace.active_tab_index();
                            let initial = view
                                .workspace
                                .custom_title(cur_ix)
                                .map(str::to_owned)
                                .unwrap_or_else(|| view.workspace.tab_title(cur_ix));
                            view.open_popover(
                                PopoverMode::RenameTab,
                                initial,
                                "Blank uses heading",
                                window,
                                cx,
                            );
                        } else {
                            view.switch_to_tab_by_id(&tab_id_click, window, cx);
                        }
                    });
                },
            );

            if is_active && tab_count > 1 {
                let close_id = SharedString::from(format!("close-tab-{}", tab_id_close.as_str()));
                let close_btn = Button::new(close_id)
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .accessibility_label(format!("Close {full_title}"))
                    .tooltip(format!("Close tab ({mod_label}+Shift+W)"))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        ent_close.update(cx, |view, cx| {
                            view.close_tab_by_id(&tab_id_close, window, cx);
                        });
                    });
                tab = tab.suffix(close_btn);
            }
            tab_bar = tab_bar.child(tab);
        }

        let new_tab_btn = Button::new("new-tab-btn")
            .ghost()
            .xsmall()
            .icon(IconName::Plus)
            .accessibility_label("New tab")
            .tooltip(format!("New tab ({mod_label}+T)"))
            .on_click(cx.listener(|view, _, window, cx| {
                view.create_new_tab(window, cx);
            }));

        let settings_btn = Button::new("settings-btn")
            .ghost()
            .xsmall()
            .icon(IconName::Settings)
            .accessibility_label("Settings")
            .tooltip(format!("Settings… ({mod_label}+,)"))
            .on_click(cx.listener(|view, _, _, _| {
                let _ = view.shared.open_settings_tx.try_send(None);
            }));

        let grip_dot = || {
            div()
                .size(px(2.5))
                .rounded_full()
                .bg(cx.theme().muted_foreground)
        };
        let drag_handle = div()
            .id("window-drag-handle")
            .test_support()
            .aria_label("Move window")
            .flex_none()
            .w(px(DRAG_GRIP_WIDTH_LOGICAL))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_move()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_start_window_drag))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .child(
                        div()
                            .flex()
                            .gap(px(2.5))
                            .child(grip_dot())
                            .child(grip_dot()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(2.5))
                            .child(grip_dot())
                            .child(grip_dot()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(2.5))
                            .child(grip_dot())
                            .child(grip_dot()),
                    ),
            );

        let popover_el = self.render_popover(border_width, cx);

        div()
            .id("scratchpad-root")
            .test_support()
            .role(accesskit::Role::Document)
            .aria_label("Scratchpad editor")
            .key_context("Scratchpad")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(|v, _, window, cx| {
                if !window.is_window_active() {
                    #[cfg(target_os = "macos")]
                    {
                        let hwnd = v.shared.raw_hwnd.load(Ordering::Acquire);
                        if hwnd != 0 {
                            v.shared.controller.show_and_focus(hwnd);
                        }
                    }
                    cx.activate(true);
                    window.activate_window();
                    window.focus(&v.focus_handle, cx);
                }
            }))
            .on_action(cx.listener(Self::handle_backspace))
            .on_action(cx.listener(|v, _: &Delete, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().delete().mutated {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &BackspaceWord, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().backspace_word().mutated {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &DeleteWord, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().delete_word().mutated {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(Self::handle_enter))
            .on_action(cx.listener(|v, _: &SoftBreak, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v.workspace.active_mut().insert_soft_break();
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_left(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_right(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveWordLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_word_left(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveWordRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                v.workspace.active_mut().move_word_right(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveUp, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_up_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveDown, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: false });
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_down_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_left(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_right(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectWordLeft, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_word_left(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectWordRight, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                v.workspace.active_mut().move_word_right(true);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectUp, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_up_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectDown, w, cx| {
                v.cancel_pointer_gesture(CancelReason::KeyboardNav { extend: true });
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_down_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &LineStart, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace
                    .active_mut()
                    .move_line_start_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &LineEnd, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace
                    .active_mut()
                    .move_line_end_visual(false, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLineStart, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace
                    .active_mut()
                    .move_line_start_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectLineEnd, w, cx| {
                let layout = v.last_layout.clone();
                v.workspace.active_mut().move_line_end_visual(true, &layout);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &DocStart, w, cx| {
                v.workspace.active_mut().move_doc_start(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &DocEnd, w, cx| {
                v.workspace.active_mut().move_doc_end(false);
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &SelectAll, w, cx| {
                v.workspace.active_mut().select_all();
                v.on_selection_changed(w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleBold, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::BOLD);
                v.handle_mark_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleItalic, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::ITALIC);
                v.handle_mark_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleStrike, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::STRIKETHROUGH);
                v.handle_mark_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleCode, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_mark_checked(InlineMarks::CODE);
                v.handle_mark_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ClearFormatting, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().clear_inline_formatting() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Heading1, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(1));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading2, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(2));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading3, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(3));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading4, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(4));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading5, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(5));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Heading6, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Heading(6));
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Paragraph, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Paragraph);
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &BulletList, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::BulletList { indent: 0 });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &NumberedList, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::NumberedList { indent: 0 });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Checklist, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome =
                    v.workspace
                        .active_mut()
                        .toggle_block_kind_checked(BlockKind::Checklist {
                            indent: 0,
                            checked: false,
                        });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleChecklistOrOpenLink, w, cx| {
                if let Some(id) = v.workspace.active().footnote_ref_at_caret() {
                    let id = id.to_owned();
                    let origin = v.workspace.active().selection().head;
                    v.jump_to_footnote(&id, origin, w, cx);
                    return;
                }
                if let Some(url) = v.workspace.active().link_at_caret() {
                    let url = url.to_owned();
                    v.shared.controller.open_external_url(&url);
                    return;
                }
                let img_url = {
                    let doc = v.workspace.active();
                    let pos = doc.selection().head;
                    doc.blocks()
                        .get(pos.block)
                        .and_then(|b| b.image_at(pos.offset))
                        .map(|img| img.url.clone())
                        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                };
                if let Some(url) = img_url {
                    v.shared.controller.open_external_url(&url);
                    return;
                }
                if v.workspace.active_mut().toggle_checklist_checked() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &JumpBackFootnote, w, cx| {
                if let Some(origin) = v.last_footnote_origin.take() {
                    v.workspace.active_mut().set_cursor(origin, false);
                    v.pending_scroll_to_caret = true;
                    v.on_selection_changed(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Blockquote, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::Blockquote { depth: 1 });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &ToggleCodeBlock, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v
                    .workspace
                    .active_mut()
                    .toggle_block_kind_checked(BlockKind::CodeBlock { language: None });
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Indent, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                let outcome = v.workspace.active_mut().indent_checked();
                v.handle_edit_outcome(outcome, w, cx);
            }))
            .on_action(cx.listener(|v, _: &Outdent, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().outdent() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &MoveLineUp, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().move_line_up() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &MoveLineDown, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().move_line_down() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &DeleteLine, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().delete_current_line() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Undo, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                v.cancel_pointer_gesture(CancelReason::DocMutated);
                if v.workspace.active_mut().undo() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &Redo, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                v.cancel_pointer_gesture(CancelReason::DocMutated);
                if v.workspace.active_mut().redo() {
                    v.on_mutated(w, cx);
                }
            }))
            .on_action(cx.listener(Self::handle_copy))
            .on_action(cx.listener(Self::handle_cut))
            .on_action(cx.listener(Self::handle_paste))
            .on_action(cx.listener(Self::handle_paste_raw))
            .on_action(cx.listener(|v, _: &CopyAllMarkdown, _, cx| {
                let md = v.workspace.active().to_markdown();
                v.write_clipboard(&md, cx);
                v.set_status("Copied Markdown", cx);
            }))
            .on_action(cx.listener(|v, _: &CopyAllPlain, _, cx| {
                let plain = v.workspace.active().to_plain_text();
                v.write_clipboard(&plain, cx);
                v.set_status("Copied plain text", cx);
            }))
            .on_action(cx.listener(move |v, _: &ClearTab, w, cx| {
                if v.has_open_popover() {
                    return;
                }
                if v.workspace.active_mut().clear_slot() {
                    v.last_footnote_origin = None;
                    v.on_mutated(w, cx);
                    v.set_status(format!("Cleared — {mod_label}+Z to undo"), cx);
                }
            }))
            .on_action(cx.listener(|v, _: &OpenFind, w, cx| {
                v.open_popover(PopoverMode::Find, String::new(), "Find in tab…", w, cx);
            }))
            .on_action(cx.listener(|v, _: &OpenLinkPill, w, cx| {
                let doc = v.workspace.active();
                let initial = if doc.selection().is_collapsed()
                    && doc.active_marks().contains(InlineMarks::CODE)
                {
                    ""
                } else {
                    doc.link_at_caret().unwrap_or("")
                }
                .to_owned();
                v.open_popover(PopoverMode::Link, initial, "https://…", w, cx);
            }))
            .on_action(cx.listener(|v, _: &OpenSettings, _, _cx| {
                let _ = v.shared.open_settings_tx.try_send(None);
            }))
            .on_action(cx.listener(Self::handle_escape))
            .on_action(cx.listener(|v, _: &DismissWindow, _, cx| {
                v.dismiss_self(cx);
            }))
            .on_action(cx.listener(|v, _: &TogglePin, _, cx| {
                v.toggle_pin(cx);
            }))
            .on_action(cx.listener(|v, _: &NewTab, w, cx| v.create_new_tab(w, cx)))
            .on_action(cx.listener(|v, _: &CloseTab, w, cx| {
                let ix = v.workspace.active_tab_index();
                v.close_tab_at(ix, w, cx);
            }))
            .on_action(cx.listener(|v, _: &RenameTab, w, cx| {
                let ix = v.workspace.active_tab_index();
                let initial = v
                    .workspace
                    .custom_title(ix)
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.workspace.tab_title(ix));
                v.open_popover(PopoverMode::RenameTab, initial, "Blank uses heading", w, cx);
            }))
            .on_action(cx.listener(|v, _: &MoveTabLeft, _, cx| v.move_active_tab(-1, cx)))
            .on_action(cx.listener(|v, _: &MoveTabRight, _, cx| v.move_active_tab(1, cx)))
            .on_action(cx.listener(|v, _: &Tab1, w, cx| v.switch_to_tab(0, w, cx)))
            .on_action(cx.listener(|v, _: &Tab2, w, cx| v.switch_to_tab(1, w, cx)))
            .on_action(cx.listener(|v, _: &Tab3, w, cx| v.switch_to_tab(2, w, cx)))
            .on_action(cx.listener(|v, _: &Tab4, w, cx| v.switch_to_tab(3, w, cx)))
            .on_action(cx.listener(|v, _: &Tab5, w, cx| v.switch_to_tab(4, w, cx)))
            .on_action(cx.listener(|v, _: &Tab6, w, cx| v.switch_to_tab(5, w, cx)))
            .on_action(cx.listener(|v, _: &Tab7, w, cx| v.switch_to_tab(6, w, cx)))
            .on_action(cx.listener(|v, _: &Tab8, w, cx| v.switch_to_tab(7, w, cx)))
            .on_action(cx.listener(|v, _: &Tab9, w, cx| v.switch_to_tab(8, w, cx)))
            .on_action(cx.listener(|v, _: &NextTab, w, cx| {
                let count = v.workspace.tab_count();
                if count > 1 {
                    let next = (v.workspace.active_tab_index() + 1) % count;
                    v.switch_to_tab(next, w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &PrevTab, w, cx| {
                let count = v.workspace.tab_count();
                if count > 1 {
                    let prev = (v.workspace.active_tab_index() + count - 1) % count;
                    v.switch_to_tab(prev, w, cx);
                }
            }))
            .on_action(cx.listener(|v, _: &QuitApp, _, cx| {
                v.flush_sync_all();
                cx.quit();
            }))
            // Slim draggable app bar with gpui_kit::component TabBar, + and Settings buttons, drag grip.
            .child(
                h_flex()
                    .id("scratchpad-app-bar")
                    .test_support()
                    .h(px(DRAG_BAR_HEIGHT_LOGICAL))
                    .w_full()
                    .items_center()
                    .bg(cx.theme().background)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_start_window_drag))
                    .child(
                        div()
                            .flex_none()
                            .w(px(spacing.app_bar_pad_x))
                            .h_full()
                            .border_b(border_width)
                            .border_color(cx.theme().border),
                    )
                    .child(tab_bar)
                    .child(
                        h_flex()
                            .flex_grow(1.0)
                            .flex_shrink_0()
                            .h_full()
                            .items_center()
                            .justify_between()
                            .pl(px(APP_BAR_GAP_LOGICAL))
                            .pr(px(spacing.app_bar_pad_x))
                            .gap(px(APP_BAR_GROUP_GAP_LOGICAL))
                            .border_b(border_width)
                            .border_color(cx.theme().border)
                            .child(new_tab_btn)
                            .child(
                                h_flex()
                                    .flex_none()
                                    .h_full()
                                    .items_center()
                                    .gap(px(APP_BAR_GAP_LOGICAL))
                                    .child(settings_btn)
                                    .child(drag_handle),
                            ),
                    ),
            )
            // Non-blocking setup/conflict banner when global shortcut needs attention
            .when_some(
                (!self.setup_banner_dismissed)
                    .then(|| self.hotkey_error.clone())
                    .flatten(),
                |this, err| {
                    let ent_fix = cx.entity().clone();
                    let ent_dismiss = ent_fix.clone();
                    this.child(
                        h_flex()
                            .id("setup-attention-banner")
                            .test_support()
                            .role(accesskit::Role::Alert)
                            .w_full()
                            .px_3()
                            .py(px(6.0))
                            .bg(cx.theme().popover)
                            .border_b(border_width)
                            .border_color(cx.theme().danger)
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_color(cx.theme().danger)
                                    .child(err),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("setup-banner-fix-btn")
                                            .primary()
                                            .xsmall()
                                            .label("Fix setup")
                                            .on_click(move |_, _, cx| {
                                                ent_fix.update(cx, |v, _| {
                                                    #[cfg(target_os = "macos")]
                                                    let target = Some(SettingsSection::Permissions);
                                                    #[cfg(not(target_os = "macos"))]
                                                    let target =
                                                        Some(SettingsSection::ShortcutsPrivacy);
                                                    let _ =
                                                        v.shared.open_settings_tx.try_send(target);
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new("setup-banner-dismiss-btn")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Close)
                                            .accessibility_label("Dismiss notice")
                                            .on_click(move |_, _, cx| {
                                                ent_dismiss.update(cx, |v, cx| {
                                                    v.setup_banner_dismissed = true;
                                                    if let Some((ref msg, _)) = v.status_pill
                                                        && v.hotkey_error.as_deref()
                                                            == Some(msg.as_str())
                                                    {
                                                        v.status_pill = None;
                                                    }
                                                    cx.notify();
                                                });
                                            }),
                                    ),
                            ),
                    )
                },
            )
            // Non-blocking conflict copy banner shown only when viewing a conflict copy tab
            .when_some(self.active_conflict(), |this, conflict| {
                let orig_label = self.conflict_original_label(&conflict);
                let has_orig = conflict.original_tab_id.is_some();
                let banner_msg = format!(
                    "Conflict copy from offline edit — review and merge into {orig_label}."
                );
                let ent_open = cx.entity().clone();
                let ent_del = ent_open.clone();
                let ent_dismiss = ent_open.clone();
                this.child(
                    h_flex()
                        .id("conflict-copy-banner")
                        .test_support()
                        .role(accesskit::Role::Alert)
                        .aria_label(banner_msg.clone())
                        .w_full()
                        .flex_wrap()
                        .px_3()
                        .py(px(6.0))
                        .bg(cx.theme().popover)
                        .border_b(border_width)
                        .border_color(cx.theme().warning)
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .min_w(px(140.0))
                                .flex_1()
                                .truncate()
                                .text_color(cx.theme().foreground)
                                .child(banner_msg),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap_1()
                                .when(has_orig, |row| {
                                    row.child(
                                        Button::new("conflict-banner-open-original-btn")
                                            .outline()
                                            .xsmall()
                                            .label("Open Original")
                                            .accessibility_label("Open original note")
                                            .on_click(move |_, window, cx| {
                                                ent_open.update(cx, |v, cx| {
                                                    v.open_conflict_original(window, cx);
                                                });
                                            }),
                                    )
                                })
                                .child(
                                    Button::new("conflict-banner-delete-btn")
                                        .ghost()
                                        .xsmall()
                                        .label("Delete Conflict Copy")
                                        .accessibility_label("Delete conflict copy")
                                        .on_click(move |_, window, cx| {
                                            ent_del.update(cx, |v, cx| {
                                                v.delete_active_conflict_copy(window, cx);
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("conflict-banner-dismiss-btn")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .accessibility_label("Dismiss conflict banner")
                                        .on_click(move |_, _, cx| {
                                            ent_dismiss.update(cx, |v, cx| {
                                                v.dismiss_active_conflict_banner(cx);
                                            });
                                        }),
                                ),
                        ),
                )
            })
            // Main distraction-free writing canvas (custom Element preserving flat-block WYSIWYG + IME).
            .child(
                div()
                    .id("scratchpad-editor-canvas")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .px(px(spacing.editor_pad_x))
                    .pt(px(EDITOR_PAD_TOP_LOGICAL))
                    .pb(px(EDITOR_PAD_BOTTOM_LOGICAL))
                    .overflow_hidden()
                    .cursor_text()
                    .on_hover(cx.listener(|v, hovered, _, cx| {
                        if !hovered && v.hovered_link_url.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_scroll(cx.listener(Self::on_scroll_wheel))
                    .child(WysiwygEditorElement {
                        view: cx.entity().clone(),
                        theme: self.theme.clone(),
                        typography,
                    })
                    .when_some(popover_el, |this, pill| {
                        this.child(
                            div()
                                .absolute()
                                .top_2()
                                .left_3()
                                .right_3()
                                .flex()
                                .justify_end()
                                .child(pill),
                        )
                    }),
            )
            // Slim 22 px micro-footer (clickable Unpin badge when pinned + word & char count)
            .child(
                h_flex()
                    .id("scratchpad-footer")
                    .test_support()
                    .h(px(MICRO_FOOTER_HEIGHT_LOGICAL))
                    .w_full()
                    .min_w_0()
                    .px(px(spacing.footer_pad_x))
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .when(show_pinned_pill, |this| {
                        let ent_unpin = cx.entity().clone();
                        this.child(
                            Button::new("footer-unpin-btn")
                                .ghost()
                                .xsmall()
                                .label("Pinned ×")
                                .accessibility_label("Unpin window")
                                .on_click(move |_, _, cx| {
                                    ent_unpin.update(cx, |v, cx| v.toggle_pin(cx));
                                }),
                        )
                    })
                    .when_some(self.footer_sync_badge(), |this, (label, aria, is_warn)| {
                        let ent_sync = cx.entity().clone();
                        let jump_conflict_id = matches!(
                            self.sync_status,
                            scratchpad_storage::sync::SyncStatus::ConflictCount(_)
                        )
                        .then(|| {
                            self.unresolved_conflicts
                                .first()
                                .map(|c| c.conflict_tab_id.clone())
                        })
                        .flatten();
                        let btn = Button::new("footer-sync-badge")
                            .ghost()
                            .xsmall()
                            .label(label)
                            .accessibility_label(aria)
                            .on_click(move |_, window, cx| {
                                if let Some(ref cid) = jump_conflict_id {
                                    let cid = cid.clone();
                                    ent_sync.update(cx, |v, cx| {
                                        v.focus_tab_by_id(&cid, window, cx);
                                    });
                                } else {
                                    ent_sync.update(cx, |v, _| {
                                        let _ = v
                                            .shared
                                            .open_settings_tx
                                            .try_send(Some(SettingsSection::Sync));
                                    });
                                }
                            });
                        let btn = if is_warn { btn.warning() } else { btn };
                        this.child(btn)
                    })
                    .child(
                        div()
                            .id("scratchpad-status-text")
                            .test_support()
                            .role(accesskit::Role::Status)
                            .aria_label(status_text.clone())
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(status_text),
                    ),
            )
            // Seamless outer border overlay matching native window corner radius (painted above children)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(corner_radius))
                    .border(border_width)
                    .border_color(border_color),
            )
    }
}
