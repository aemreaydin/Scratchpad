pub mod editor_element;
pub mod settings_view;
pub mod sync_service;
pub mod sync_watcher;
pub mod syntax;
pub mod theme;
pub mod theme_catalog;
pub mod theme_color;
pub mod update_service;
pub mod view;

const _: () = assert!(scratchpad_core::MAX_DOC_BYTES == scratchpad_storage::MAX_DOC_BYTES);
const _: () =
    assert!(scratchpad_core::MAX_URL_BYTES == scratchpad_platform::MAX_EXTERNAL_URL_BYTES);
