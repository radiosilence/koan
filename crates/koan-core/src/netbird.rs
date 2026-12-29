//! NetBird on this machine, through its CLI: whether it is connected, and the
//! machine's name on its network. What a device sharing its library is
//! reached at away from home, by phones with NetBird, as with `tailscale`.

use std::process::Command;

use crate::vpn_cli;

/// The machine's name on the NetBird network, `mac.netbird.cloud`, while it is
/// connected.
pub fn status() -> Option<String> {
    let cli = vpn_cli::find(
        "netbird",
        "/Applications/NetBird.app/Contents/MacOS/netbird",
    )?;
    let out = vpn_cli::run(Command::new(cli).args(["status", "--json"]))
        .inspect_err(|e| log::info!("netbird: no status: {e}"))
        .ok()?;
    name(&out)
}

fn name(status: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(status)
        .inspect_err(|e| log::info!("netbird: unreadable status: {e}"))
        .ok()?;
    // NetBird before 0.67 has no `daemonStatus`, only the management server's.
    let connected = match json.get("daemonStatus") {
        Some(daemon) => daemon == "Connected",
        None => json["management"]["connected"] == true,
    };
    if !connected {
        return None;
    }
    // Empty when the connection belongs to another user of the machine.
    let name = json["fqdn"].as_str()?.trim_end_matches('.');
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::name;

    #[test]
    fn a_connected_machine_has_a_name() {
        assert_eq!(
            name(r#"{"daemonStatus": "Connected", "fqdn": "mac.netbird.cloud"}"#).as_deref(),
            Some("mac.netbird.cloud")
        );
        assert_eq!(
            name(r#"{"daemonStatus": "Connecting", "fqdn": "mac.netbird.cloud"}"#),
            None
        );
        assert_eq!(name(r#"{"daemonStatus": "NeedsLogin", "fqdn": ""}"#), None);
        assert_eq!(name(r#"{"daemonStatus": "Connected", "fqdn": ""}"#), None);
        assert_eq!(name("Error: failed to connect to daemon"), None);
    }

    #[test]
    fn an_older_netbird_is_read_by_its_management_connection() {
        assert_eq!(
            name(r#"{"management": {"connected": true}, "fqdn": "mac.netbird.cloud"}"#).as_deref(),
            Some("mac.netbird.cloud")
        );
        assert_eq!(
            name(r#"{"management": {"connected": false}, "fqdn": "mac.netbird.cloud"}"#),
            None
        );
        assert_eq!(name(r#"{"fqdn": "mac.netbird.cloud"}"#), None);
    }
}
