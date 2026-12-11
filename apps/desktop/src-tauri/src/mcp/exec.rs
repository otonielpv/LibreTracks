//! The only executor of the MCP server: the same one a network guest uses
//! (`link::proxy::handle_invoke`), plus the `hostOnly` commands that only the
//! host's own assistant may run.

use libretracks_link::{Grants, Role as LinkRole};
use libretracks_mcp::Role;
use serde_json::Value;
use tauri::AppHandle;

use crate::link::proxy::{handle_invoke, role_allows};
use crate::link::proxy_dispatch::{access, dispatch, ProxyAccess};

pub fn link_role(role: Role) -> LinkRole {
    match role {
        Role::Viewer => LinkRole::Viewer,
        Role::Controller => LinkRole::Controller,
        Role::Editor => LinkRole::Editor,
    }
}

/// What may run for this MCP role. A `hostOnly` command needs Editor; the
/// rest follow the same table and roles as a network guest. Pure, so it is
/// tested without an app.
pub fn authorize(role: Role, command: &str) -> Result<ProxyAccess, String> {
    let Some(kind) = access(command) else {
        return Err(format!("command '{command}' is not available to the assistant"));
    };
    let allowed = match kind {
        ProxyAccess::HostOnly => role >= Role::Editor,
        other => role_allows(link_role(role), other),
    };
    if allowed {
        Ok(kind)
    } else {
        Err(format!("command '{command}' needs a higher role than {role:?}"))
    }
}

/// Run one command as the assistant. Tools never call anything else.
pub async fn run_command(
    app: &AppHandle,
    role: Role,
    command: &str,
    args: Value,
) -> Result<Value, String> {
    match authorize(role, command)? {
        ProxyAccess::HostOnly => {
            // `hostOnly` commands skip `handle_invoke`, so the reference-mode
            // barrier has to be applied here too.
            if !crate::state::reference_guard::proxied_command_allowed(command) {
                return Err(
                    crate::state::reference_guard::blocked_command_error(command).to_string()
                );
            }
            dispatch(app, command, args).await
        }
        _ => handle_invoke(
            app,
            Grants {
                role: link_role(role),
            },
            command,
            args,
        )
        .await
        .map_err(|failure| {
            failure
                .message
                .unwrap_or_else(|| format!("{:?}", failure.reason))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_only_commands_run_for_the_assistant_editor_only() {
        for command in [
            "create_empty_song",
            "import_audio_files_from_paths",
            "import_song_package",
            "analyze_song",
            "apply_song_analysis",
            "save_project",
        ] {
            assert_eq!(authorize(Role::Editor, command), Ok(ProxyAccess::HostOnly));
            assert!(authorize(Role::Controller, command).is_err());
            assert!(authorize(Role::Viewer, command).is_err());
            // The same command through the network path is never allowed.
            for role in [LinkRole::Viewer, LinkRole::Controller, LinkRole::Editor] {
                assert!(
                    crate::link::proxy::gate(role, command).is_err(),
                    "{command} must be unreachable from the network as {role:?}"
                );
            }
        }
    }

    #[test]
    fn regular_commands_follow_the_guest_roles() {
        assert_eq!(authorize(Role::Viewer, "get_song_view"), Ok(ProxyAccess::View));
        assert!(authorize(Role::Viewer, "play_transport").is_err());
        assert_eq!(authorize(Role::Controller, "play_transport"), Ok(ProxyAccess::Control));
        assert!(authorize(Role::Controller, "move_clip").is_err());
        assert_eq!(authorize(Role::Editor, "move_clip"), Ok(ProxyAccess::Edit));
        // Local to a device, or blocked: not available.
        assert!(authorize(Role::Editor, "get_audio_output_devices").is_err());
        assert!(authorize(Role::Editor, "pick_library_files").is_err());
        assert!(authorize(Role::Editor, "no_such_command").is_err());
    }

    #[test]
    fn the_assistant_management_commands_are_never_reachable_by_it() {
        for command in [
            "mcp_status",
            "mcp_set_enabled",
            "mcp_set_role",
            "mcp_set_allow_edit_playing",
            "mcp_regenerate_token",
            "mcp_pause",
            "mcp_activity_log",
        ] {
            assert!(authorize(Role::Editor, command).is_err());
        }
    }
}
