mod binary;
mod coverage_manifest;
mod properties;
mod security_and_perf;
mod sync_ui;
mod workflows;

use gpui_kit::{
    AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use parking_lot::Mutex;
use scratchpad_app::settings_view::{SettingsSection, SettingsView, SystemIntegrationController};
use scratchpad_app::theme::Theme;
use scratchpad_app::update_service::{
    InstallMode, UpdateController, UpdateState, UpdateUiMessage, VerifiedUpdateOffer,
    new_update_channel,
};
use scratchpad_app::view::{ScratchpadView, SharedAppState};
use scratchpad_platform::{
    LogicalSize, PhysicalRect, PlatformError, StartupRegistrar, SystemIntegrationReport,
    SystemSettingsPane, VisibilityState, WindowAnchor, WindowController,
};
use scratchpad_storage::{AppSettings, StorageBackend, WorkspaceStorage};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU64, AtomicUsize, Ordering};

pub struct HermeticWindowController {
    pub opened_urls: Mutex<Vec<String>>,
    pub clipboard_writes: Mutex<Vec<(String, bool)>>,
    pub topmost: AtomicBool,
    pub hidden_calls: AtomicUsize,
    pub show_calls: AtomicUsize,
}

impl Default for HermeticWindowController {
    fn default() -> Self {
        Self {
            opened_urls: Mutex::new(Vec::new()),
            clipboard_writes: Mutex::new(Vec::new()),
            topmost: AtomicBool::new(false),
            hidden_calls: AtomicUsize::new(0),
            show_calls: AtomicUsize::new(0),
        }
    }
}

impl HermeticWindowController {
    pub fn show_count(&self) -> usize {
        self.show_calls.load(Ordering::SeqCst)
    }
    pub fn take_opened_urls(&self) -> Vec<String> {
        std::mem::take(&mut *self.opened_urls.lock())
    }

    pub fn take_clipboard_writes(&self) -> Vec<(String, bool)> {
        std::mem::take(&mut *self.clipboard_writes.lock())
    }
}

impl WindowController for HermeticWindowController {
    fn visibility_state(&self, _raw_handle: isize) -> VisibilityState {
        VisibilityState::VisibleOnCurrentDesktop
    }
    fn position_on_cursor_monitor(&self, _: isize, _: LogicalSize, _: WindowAnchor) {}
    fn position_on_window_monitor(&self, _: isize, _: LogicalSize, _: WindowAnchor) {}
    fn position_at_manual_origin(
        &self,
        _: isize,
        _: LogicalSize,
        _: i32,
        _: i32,
    ) -> Option<PhysicalRect> {
        None
    }
    fn drag_window_to_cursor(
        &self,
        _: isize,
        _: LogicalSize,
        _: f32,
        _: f32,
    ) -> Option<PhysicalRect> {
        None
    }
    fn window_rect(&self, _: isize) -> Option<PhysicalRect> {
        Some(PhysicalRect {
            x: 100,
            y: 100,
            width: 740,
            height: 520,
        })
    }
    fn cursor_screen_pos(&self) -> Option<(i32, i32)> {
        Some((200, 110))
    }
    fn show_and_focus(&self, _: isize) {
        self.show_calls.fetch_add(1, Ordering::SeqCst);
    }
    fn hide_and_restore_focus(&self, _: isize, _: Option<isize>) {
        self.hidden_calls.fetch_add(1, Ordering::SeqCst);
    }
    fn set_always_on_top(&self, _: isize, topmost: bool) {
        self.topmost.store(topmost, Ordering::SeqCst);
    }
    fn configure_popup_chrome(&self, _: isize, _: bool) {}
    fn trim_working_set(&self) {}
    fn is_on_battery(&self) -> bool {
        false
    }
    fn open_external_url(&self, url: &str) -> bool {
        self.opened_urls.lock().push(url.to_owned());
        scratchpad_platform::is_allowed_external_url(url)
    }
    fn write_clipboard_text(
        &self,
        _raw_handle: isize,
        text: &str,
        exclude_from_history: bool,
    ) -> Result<(), PlatformError> {
        self.clipboard_writes
            .lock()
            .push((text.to_owned(), exclude_from_history));
        Ok(())
    }
    fn window_corner_radius(&self, _raw_handle: isize) -> f32 {
        if cfg!(target_os = "macos") { 16.0 } else { 8.0 }
    }
}

pub struct MockStartupRegistrar {
    pub enabled: AtomicBool,
    pub fail_with: Option<&'static str>,
}

impl StartupRegistrar for MockStartupRegistrar {
    fn is_enabled(&self, _expected_exe: &Path) -> Result<bool, PlatformError> {
        Ok(self.enabled.load(Ordering::SeqCst))
    }
    fn set_enabled(&self, enabled: bool, _exe_path: &Path) -> Result<(), PlatformError> {
        if let Some(msg) = self.fail_with {
            return Err(PlatformError::Os {
                op: "mock_startup",
                detail: msg.to_owned(),
            });
        }
        self.enabled.store(enabled, Ordering::SeqCst);
        Ok(())
    }
}

pub struct MockIntegrationController;

impl SystemIntegrationController for MockIntegrationController {
    fn query_report(&self, launch_at_login: bool) -> SystemIntegrationReport {
        SystemIntegrationReport {
            platform_name: "Test",
            status_bar_active: true,
            status_bar_visible: true,
            accessibility_trusted: true,
            hotkey_registered: true,
            login_item_enabled: launch_at_login,
            items: Vec::new(),
        }
    }
    fn trigger_action(&self, _item_id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn open_settings_pane(&self, _pane: SystemSettingsPane) {}
}

pub struct MockUpdateController {
    pub mode: InstallMode,
    pub opened_urls: Mutex<Vec<String>>,
    pub check_calls: AtomicUsize,
    pub download_calls: AtomicUsize,
    pub cancel_calls: AtomicUsize,
}

impl Default for MockUpdateController {
    fn default() -> Self {
        Self {
            mode: InstallMode::WindowsNsis,
            opened_urls: Mutex::new(Vec::new()),
            check_calls: AtomicUsize::new(0),
            download_calls: AtomicUsize::new(0),
            cancel_calls: AtomicUsize::new(0),
        }
    }
}

impl UpdateController for MockUpdateController {
    fn install_mode(&self) -> InstallMode {
        self.mode
    }
    fn current_version(&self) -> &str {
        "0.7.0"
    }
    fn start_check(&self, _: &AppSettings, _: bool, _: async_channel::Sender<UpdateUiMessage>) {
        self.check_calls.fetch_add(1, Ordering::SeqCst);
    }
    fn start_download(&self, _: VerifiedUpdateOffer, _: async_channel::Sender<UpdateUiMessage>) {
        self.download_calls.fetch_add(1, Ordering::SeqCst);
    }
    fn start_install(
        &self,
        _: std::path::PathBuf,
        _: VerifiedUpdateOffer,
        _: async_channel::Sender<UpdateUiMessage>,
    ) {
    }
    fn cancel(&self) {
        self.cancel_calls.fetch_add(1, Ordering::SeqCst);
    }
    fn open_external_url(&self, url: &str) -> bool {
        self.opened_urls.lock().push(url.to_owned());
        scratchpad_platform::is_allowed_external_url(url)
    }
}

pub fn make_shared_hermetic(dir: &Path) -> (Arc<SharedAppState>, Arc<HermeticWindowController>) {
    let storage: Box<dyn StorageBackend> =
        Box::new(WorkspaceStorage::open(dir).expect("open temp storage"));
    let meta = storage.load_metadata().sanitized();
    let active = storage.active_tab_id().to_owned();
    let (pos_wake_tx, _) = async_channel::bounded(4);
    let (open_settings_tx, _) = async_channel::bounded(4);
    let (idle_wake_tx, _) = async_channel::bounded(4);
    let controller = Arc::new(HermeticWindowController::default());
    let shared = Arc::new(SharedAppState {
        storage: Arc::new(Mutex::new(storage)),
        controller: controller.clone(),
        raw_hwnd: AtomicIsize::new(42),
        prev_foreground: AtomicIsize::new(0),
        active_tab_id: Mutex::new(active),
        pinned: Mutex::new(meta.pinned),
        window_size: Mutex::new(LogicalSize {
            width: meta.window_width,
            height: meta.window_height,
        }),
        manual_window_pos: Mutex::new(meta.manual_window_pos),
        settings: Mutex::new(meta.settings),
        last_run_version: Mutex::new(meta.last_run_version),
        pending_update_notice: Mutex::new(meta.pending_update_notice_version),
        pending_update_handoff: Mutex::new(None),
        meta_save_gen: AtomicU64::new(0),
        save_gens: Mutex::new(scratchpad_app::view::SaveGenerations::default()),
        settings_open: AtomicBool::new(false),
        is_dragging: AtomicBool::new(false),
        in_size_move: Mutex::new(Arc::new(AtomicBool::new(false))),
        pending_pos_cmd: Mutex::new(None),
        pos_wake_tx,
        open_settings_tx,
        idle_wake_tx,
        last_dismiss_instant: Mutex::new(None),
        suppress_blur_until: Mutex::new(None),
        render_count: AtomicUsize::new(0),
        last_render_qpc: AtomicI64::new(0),
        sync_handle: Mutex::new(None),
        sync_runtime_state: Arc::new(Mutex::new(
            scratchpad_app::sync_service::SyncRuntimeState::default(),
        )),
        active_dirty_note: Arc::new(Mutex::new(None)),
    });
    (shared, controller)
}

pub fn window_opts(width: f32, height: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Default::default(),
            size(px(width), px(height)),
        ))),
        ..Default::default()
    }
}

pub async fn open_scratchpad_window(
    cx: &mut TestAppContext,
    shared: Arc<SharedAppState>,
    width: f32,
    height: f32,
    high_contrast: bool,
    hotkey_error: Option<String>,
) -> (gpui_kit::AnyWindowHandle, Entity<ScratchpadView>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        scratchpad_app::view::bind_scratchpad_keys(cx);
        scratchpad_app::settings_view::bind_settings_keys(cx);
    });
    cx.update(|cx| {
        gpui_kit::open_window(window_opts(width, height), cx, move |window, cx| {
            let v = cx.new(|cx| {
                ScratchpadView::new(
                    shared,
                    Theme::dark(),
                    high_contrast,
                    hotkey_error,
                    window,
                    cx,
                )
            });
            let fh = v.read(cx).editor_focus_handle().clone();
            window.focus(&fh, cx);
            v
        })
    })
    .await
    .expect("open scratchpad window")
}

#[allow(clippy::too_many_arguments)]
pub async fn open_settings_window(
    cx: &mut TestAppContext,
    initial_settings: AppSettings,
    initial_section: SettingsSection,
    os_high_contrast: bool,
    update_state: UpdateState,
    update_ctrl: Arc<dyn UpdateController>,
    on_apply: scratchpad_app::settings_view::ApplySettingsFn,
) -> (
    gpui_kit::AnyWindowHandle,
    Entity<SettingsView>,
    async_channel::Receiver<UpdateUiMessage>,
) {
    let sync_ctrl: Arc<dyn scratchpad_app::sync_service::SyncUiController> = Arc::new(
        scratchpad_app::sync_service::NoopSyncUiController::new(std::path::PathBuf::from("vault")),
    );
    let on_open_tab: scratchpad_app::settings_view::OpenTabFn = Arc::new(|_, _| {});
    open_settings_window_with_sync(
        cx,
        initial_settings,
        initial_section,
        os_high_contrast,
        update_state,
        update_ctrl,
        sync_ctrl,
        on_open_tab,
        on_apply,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn open_settings_window_with_sync(
    cx: &mut TestAppContext,
    initial_settings: AppSettings,
    initial_section: SettingsSection,
    os_high_contrast: bool,
    update_state: UpdateState,
    update_ctrl: Arc<dyn UpdateController>,
    sync_ctrl: Arc<dyn scratchpad_app::sync_service::SyncUiController>,
    on_open_tab: scratchpad_app::settings_view::OpenTabFn,
    on_apply: scratchpad_app::settings_view::ApplySettingsFn,
) -> (
    gpui_kit::AnyWindowHandle,
    Entity<SettingsView>,
    async_channel::Receiver<UpdateUiMessage>,
) {
    let (update_tx, update_rx) = new_update_channel();
    let registrar: Arc<dyn StartupRegistrar> = Arc::new(MockStartupRegistrar {
        enabled: AtomicBool::new(false),
        fail_with: None,
    });
    let integration: Arc<dyn SystemIntegrationController> = Arc::new(MockIntegrationController);
    let on_close: scratchpad_app::settings_view::CloseSettingsFn = Arc::new(|| {});
    cx.update(|cx| {
        gpui_kit::init(cx);
        scratchpad_app::settings_view::bind_settings_keys(cx);
    });
    let (handle, view) = cx
        .update(|cx| {
            gpui_kit::open_window(window_opts(740.0, 520.0), cx, move |window, cx| {
                let v = cx.new(|cx| {
                    SettingsView::new(
                        initial_settings,
                        initial_section,
                        os_high_contrast,
                        "Ctrl+Alt+Space".to_owned(),
                        None,
                        registrar,
                        integration,
                        update_ctrl,
                        update_tx,
                        update_state,
                        None,
                        sync_ctrl,
                        on_open_tab,
                        on_apply,
                        on_close,
                        window,
                        cx,
                    )
                });
                let fh = v.read(cx).focus_handle.clone();
                window.focus(&fh, cx);
                v
            })
        })
        .await
        .expect("open settings window");
    (handle, view, update_rx)
}
