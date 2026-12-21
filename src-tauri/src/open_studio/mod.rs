//! Open-source creative studio extension (clean-room implementation).
//!
//! This module replaces the closed-source local extensions in the clean
//! build. Only the creative studio (infinite canvas workflows) is
//! implemented. Every other formerly-closed capability is a safe stub:
//! remote control is always refused, group automation is unavailable,
//! the local API gateway never starts, and nothing here talks to any
//! author server or telemetry endpoint.

pub mod studio;

use std::sync::Arc;

pub mod remote_control {
  pub fn is_official_sync_server(_sync_url: &str) -> bool {
    false
  }

  pub async fn verify_access(
    _app: &tauri::AppHandle,
    _sync_url: &str,
  ) -> Result<(), String> {
    Err(
      "开源版不支持远程指令控制电脑，仅支持同步账号、Cookie、代理池与聊天记录"
        .to_string(),
    )
  }

  pub fn spawn_inbound_tool_call(
    _app: tauri::AppHandle,
    _webdav: crate::storage::WebDavConfig,
    _rt: Arc<crate::self_hosted_sync::SelfHostedRealtimeRuntime>,
    _cu_settings: crate::storage::ComputerUseSettings,
    _local_dev_id: String,
    _call: crate::extensions::InboundRemoteToolCall,
  ) {
    // Remote control is intentionally not implemented in the open build.
  }

  use std::sync::Arc;
}

pub mod group_tasks {
  pub async fn is_group_automation_allowed(_app: &tauri::AppHandle) -> bool {
    false
  }

  pub fn clean_task_card_title(_raw: &str) -> String {
    String::new()
  }

  pub fn extract_deliverables_from_reply(
    _content: &str,
    _media: &[crate::storage::GroupMediaAttachment],
    _owner: Option<&crate::storage::AccountKey>,
    _owner_name: &str,
    _now_ms: u64,
  ) -> Vec<crate::storage::TaskDeliverable> {
    Vec::new()
  }
}

pub mod local_gateway {
  use std::sync::Arc;

  pub async fn start_if_enabled(
    _app: tauri::AppHandle,
    _mgr: Arc<crate::session_manager::SessionManager>,
  ) {
    // The local API gateway is intentionally not implemented.
  }

  pub fn stop_global() {}
}

pub async fn start_background_services(
  _app: tauri::AppHandle,
  _mgr: Arc<crate::session_manager::SessionManager>,
) {
}

pub fn register_plugins(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
  builder.plugin(
    tauri::plugin::Builder::<tauri::Wry, ()>::new("open-studio")
      .invoke_handler(tauri::generate_handler![
        studio::commands::studio_list_projects,
        studio::commands::studio_get_project,
        studio::commands::studio_create_project,
        studio::commands::studio_save_project,
        studio::commands::studio_delete_project,
        studio::commands::studio_run_project,
        studio::commands::studio_get_status,
        studio::commands::studio_import_asset,
        studio::commands::studio_read_output_file,
      ])
      .build(),
  )
}

pub fn on_app_exit() {}
