//! MC 天气启动器 —— Tauri 2 入口。
//!
//! 模块划分：
//! - `paths`：数据目录解析
//! - `model`：前后端交换的数据结构
//! - `config`：全局配置读写
//! - `accounts`：账号管理
//! - `versions`：版本清单 / 本地实例 / 下载
//! - `launch`：游戏启动
//! - `java`：Java 运行时检测
//! - `loaders`：模组加载器
//! - `content`：模组 / 光影 / 资源包 / 世界 / 整合包
//! - `ai`：AI 助手对话
//! - `lan`：联机（P2P 联机内核管理）
//! - `update`：启动器自更新（GitHub Releases）

mod accounts;
mod ai;
mod server_ai;
mod authlib;
mod avatar;
mod cancel;
mod config;
mod content;
mod diagnose;
mod download;
mod import;
mod java;
mod lan;
mod launch;
mod loaders;
mod logs;
mod maps;
mod mirror;
mod modcheck;
mod model;
mod modpack;
mod music;
mod optimize;
mod options;
mod paths;
mod profile;
mod recording;
mod provision;
mod diag_log;
mod game_monitor;
mod instances;
mod secret;
mod server;
mod server_music;
mod system;
mod update;
mod verify_cache;
mod versions;
mod weather;

#[tauri::command]
fn exit_launcher(app: tauri::AppHandle) {
    // 游戏已确认拉起且没有服务器在运行：关闭启动器，由轻量监控程序继续看护。
    app.exit(0);
}

#[tauri::command]
fn system_locale() -> String {
    sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 旧版本可能把 AI Key 以明文写进 launcher.json；启动时迁移一次。
    if let Err(err) = config::migrate_legacy_key() {
        eprintln!("迁移旧版 AI Key 失败：{err}");
    }
    // 0.10.8：初始堆默认改为 0（按需），把沿用旧默认值的配置迁移过来。
    if let Err(err) = config::migrate_memory_policy() {
        eprintln!("迁移旧版内存默认值失败：{err}");
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(accounts::MsAuthState::default())
        .manage(lan::LanState::default())
        .manage(server::ServerManager::default())
        .manage(recording::RecordingState::default())
        .invoke_handler(tauri::generate_handler![
            // 配置
            config::get_config,
            config::save_config,
            system_locale,
            // 启动器自更新
            update::launcher_version,
            update::is_pro_build,
            update::check_launcher_update,
            update::download_launcher_update,
            update::install_launcher_update,
            // 现实天气（背景自动切换）
            weather::current_weather,
            weather::current_weather_at,
            // 账号
            accounts::list_accounts,
            accounts::add_offline_account,
            accounts::third_party_login,
            accounts::ms_login_start,
            accounts::ms_login_poll,
            accounts::ms_login_authorization_start,
            accounts::ms_login_authorization_wait,
            accounts::ms_login_authorization_cancel,
            accounts::select_account,
            accounts::remove_account,
            accounts::refresh_account,
            avatar::get_account_avatar,
            profile::get_account_profile,
            profile::upload_account_skin,
            profile::reset_account_skin,
            profile::set_account_cape,
            open_external_url,
            // 版本
            versions::get_manifest,
            versions::list_local_versions,
            versions::download_version,
            // HMCL 风格实例操作：重命名 / 复制 / 删除（启动器回收站）/ 清理日志 / 打开目录 / 快速进入
            instances::rename_instance,
            instances::duplicate_instance,
            instances::delete_instance,
            instances::clean_instance_logs,
            instances::open_instance_dir,
            instances::set_instance_quick_play,
            // 其他启动器游戏接入
            import::scan_other_launchers,
            import::scan_other_launchers_report,
            import::import_external_game,
            // 启动
            launch::launch_version,
            launch::take_pending_game_exit,
            exit_launcher,
            diag_log::ui_diag,
            diag_log::read_ui_log,
            // 实例选项（语言 / 跳过开场提示）
            options::get_instance_options,
            options::save_instance_options,
            // 游戏优化（渲染设置 / JVM 调优 / 性能模组）
            options::get_game_tuning,
            options::apply_game_tuning,
            options::apply_game_tuning_preset,
            options::restore_game_tuning,
            optimize::preview_optimize_args,
            optimize::get_optimize_overview,
            optimize::install_perf_mods,
            diagnose::diagnose_instance,
            diagnose::diagnose_launch_error,
            modcheck::preflight_instance,
            // Java
            java::detect_java,
            java::refresh_java,
            java::download_jre,
            // 加载器
            loaders::list_loader,
            loaders::install_loader,
            // 内容
            content::search_content,
            content::fetch_icon,
            content::content_versions,
            content::plan_content_install,
            content::plan_content_install_server,
            content::check_content_updates,
            content::content_update_changelog,
            content::update_instance_content,
            content::download_content,
            content::download_content_server,
            content::download_content_selected,
            content::download_content_export,
            cancel::cancel_task,
            modpack::install_modpack,
            modpack::inspect_local_modpack,
            modpack::install_local_modpack,
            modpack::fetch_modpack_url,
            modpack::export_modpack,
            logs::list_instance_logs,
            logs::read_instance_log,
            logs::delete_instance_log,
            logs::open_instance_logs_dir,
            content::project_versions,
            content::list_installed,
            content::delete_installed,
            content::list_instance_content,
            content::import_instance_content,
            content::set_instance_content_enabled,
            content::set_instance_content_enabled_batch,
            content::delete_instance_content,
            content::delete_instance_content_batch,
            content::open_instance_content_dir,
            content::get_instance_dir,
            content::set_instance_isolation,
            content::import_local,
            // 地图管理（存档导入 / 导出 / 重命名 / 删除）
            maps::list_instance_maps,
            maps::import_instance_maps,
            maps::export_instance_map,
            maps::rename_instance_map,
            maps::delete_instance_map,
            maps::open_instance_maps_dir,
            // AI
            ai::ai_chat,
            ai::ai_config_status,
            // 音乐播放器
            music::music_default_dir,
            music::music_scan,
            music::music_lyrics,
            music::music_cover,
            music::music_search_online,
            music::music_download_online,
            music::music_stream_url,
            music::music_online_lyrics,
            music::music_account_status,
            music::music_account_logout,
            music::music_account_qr_start,
            music::music_account_qr_poll,
            // 联机
            lan::lan_ensure_started,
            lan::lan_runtime,
            lan::lan_state,
            lan::lan_create_room,
            lan::lan_create_server_room,
            lan::lan_server_room_info,
            lan::lan_join_room,
            lan::lan_reset,
            lan::lan_stop,
            lan::lan_open_core_dir,
            lan::lan_open_project_page,
            // 独立服务器
            server::list_servers,
            server::get_server,
            server::get_server_status,
            server::create_server,
            server::inspect_external_server,
            server::import_external_server,
            server::start_server,
            server::stop_server,
            server::kill_server,
            server::send_server_command,
            server::get_server_log,
            server::clear_server_log,
            server::list_server_backups,
            server::create_server_backup,
            server::delete_server_backup,
            server::restore_server_backup,
            server::get_server_players,
            server::server_player_action,
            server::set_server_whitelist,
            server::get_server_properties,
            server::save_server_properties,
            server::update_server,
            server::set_server_eula,
            server::delete_server,
            server::list_server_files,
            server::set_server_file_enabled,
            server::delete_server_file,
            server::import_server_files,
            server::open_server_folder,
            server_music::server_music_state,
            server_music::server_music_add_local,
            server_music::server_music_add_online,
            server_music::server_music_remove,
            server_music::server_music_update_config,
            server_music::server_music_play,
            server_music::server_music_stop,
            server_music::server_music_next,
            server_music::server_music_prev,
            server_ai::server_ai_context,
            server_ai::server_ai_chat,
            // 录屏
            recording::recording_status,
            recording::recording_start,
            recording::recording_stop,
            recording::recording_list,
            recording::recording_delete,
            recording::recording_open_dir,
        ])
        .build(tauri::generate_context!())
        .expect("启动器初始化失败");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            let state = tauri::Manager::state::<lan::LanState>(app_handle);
            lan::shutdown(&state);
        }
    });
}

/// 校验微软登录链接：https + 微软官方域名（含子域）。
fn validate_login_url(url: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "登录链接无效".to_string())?;
    if parsed.scheme() != "https" {
        return Err("登录链接必须使用 https".into());
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let allowed = [
        "microsoft.com",
        "microsoftonline.com",
        "live.com",
        "microsoftonline.cn",
    ];
    if !allowed
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
    {
        return Err("不支持的登录链接域名".into());
    }
    Ok(parsed)
}

/// 用系统默认浏览器打开微软登录页。
///
/// 只允许微软官方域名，避免前端把任意 URL 传给系统 shell。
#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let parsed = validate_login_url(&url)?;

    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", "", parsed.as_str()])
        .status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open")
        .arg(parsed.as_str())
        .status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open")
        .arg(parsed.as_str())
        .status();

    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("系统浏览器启动失败".into()),
        Err(e) => Err(format!("系统浏览器启动失败：{e}")),
    }
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // 轻量监控模式：不初始化 Tauri / WebView，只等待游戏进程退出。
    if let Some(pos) = args.iter().position(|a| a.to_string_lossy() == "--game-monitor") {
        if let Some(path) = args.get(pos + 1) {
            let code = game_monitor::run_monitor(std::path::Path::new(path));
            std::process::exit(code);
        }
        std::process::exit(2);
    }
    // 监控程序因游戏异常退出重新拉起启动器时，记录退出报告路径。
    if let Some(pos) = args
        .iter()
        .position(|a| a.to_string_lossy() == "--game-exit-report")
        && let Some(path) = args.get(pos + 1)
    {
        launch::set_pending_game_exit_report(std::path::PathBuf::from(path));
    }
    run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_url_allows_microsoft_domains() {
        assert!(validate_login_url("https://microsoft.com/link").is_ok());
        assert!(
            validate_login_url("https://login.microsoftonline.com/common/oauth2/deviceauth")
                .is_ok()
        );
        assert!(validate_login_url("https://account.live.com/").is_ok());
    }

    #[test]
    fn login_url_rejects_lookalikes_and_http() {
        assert!(validate_login_url("https://microsoft.com.evil.example/").is_err());
        assert!(validate_login_url("https://evil-microsoft.com/").is_err());
        assert!(validate_login_url("http://microsoft.com/link").is_err());
        assert!(validate_login_url("javascript:alert(1)").is_err());
    }
}
