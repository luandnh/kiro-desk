use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Embedded agent prompt from `assets/agents/prompt.txt`.
pub const AGENT_PROMPT_RAW: &str = include_str!("../../../assets/agents/prompt.txt");

/// Plain-text prompt trimmed of trailing whitespace, matching `agentPrompt()` in `agentFile.ts`.
pub fn agent_prompt() -> &'static str {
    AGENT_PROMPT_RAW.trim_end()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentInstallAction {
    Installed,
    Updated,
    Unchanged,
    KeptYours,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInstallResult {
    pub action: AgentInstallAction,
    pub target: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub timeout: u64,
}

/// kiro V3's agent schema, as far as Kiro Desk sets it. Must carry NO `allowedTools` or
/// `toolsSettings`: kiro V3 skips an agent file with either as a kiro 2.x agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroAgent {
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
    pub tools: Vec<String>,
    pub resources: Vec<String>,
    pub hooks: Vec<serde_json::Value>,
    pub include_mcp_json: bool,
}

/// Returns the current executable path as a string, falling back to `"kiro-desk"`.
pub fn default_exe_path() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "kiro-desk".to_string())
}

/// Builds the kiro V3 agent configuration pointing `mcpServers["kiro-desk"]` to
/// `{ "command": exe_path, "args": ["mcp"], "env": {}, "timeout": 10000 }`.
pub fn agent_config(prompt: &str, exe_path: &str) -> KiroAgent {
    let mut mcp_servers = BTreeMap::new();
    mcp_servers.insert(
        "kiro-desk".to_string(),
        McpServerConfig {
            command: exe_path.to_string(),
            args: vec!["mcp".to_string()],
            env: BTreeMap::new(),
            timeout: 10_000,
        },
    );
    KiroAgent {
        name: "kiro-desk".to_string(),
        description: "Kiro Desk \u{2014} an AI assistant you talk to over a web interface."
            .to_string(),
        prompt: prompt.to_string(),
        mcp_servers,
        tools: vec!["*".to_string()],
        resources: Vec::new(),
        hooks: Vec::new(),
        include_mcp_json: true,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Installs `<home>/.kiro/agents/kiro-desk.json` using the current executable as the MCP server
/// command, protected by a SHA-256 stamp in `<data_dir>/agent-stamp`.
pub fn install_agent_file(home: &Path, data_dir: &Path) -> io::Result<AgentInstallResult> {
    let exe = default_exe_path();
    install_agent_file_with_exe(home, data_dir, &exe)
}

/// Same as [`install_agent_file`], with an explicit executable path for `mcpServers["kiro-desk"]`.
pub fn install_agent_file_with_exe(
    home: &Path,
    data_dir: &Path,
    exe_path: &str,
) -> io::Result<AgentInstallResult> {
    let target = home.join(".kiro").join("agents").join("kiro-desk.json");
    let config = agent_config(agent_prompt(), exe_path);
    let mut desired = serde_json::to_string_pretty(&config)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    desired.push('\n');
    let desired_hash = sha256_hex(desired.as_bytes());

    let stamp_file = data_dir.join("agent-stamp");
    let stamp = std::fs::read_to_string(&stamp_file)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let write_files = || -> io::Result<()> {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, &desired)?;
        std::fs::create_dir_all(data_dir)?;
        std::fs::write(&stamp_file, format!("{desired_hash}\n"))?;
        Ok(())
    };

    // symlink_metadata (lstat), not exists(): a dangling symlink must be detected and replaced.
    let current = match std::fs::symlink_metadata(&target) {
        Ok(meta) => Some(meta),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };

    let Some(meta) = current else {
        write_files()?;
        return Ok(AgentInstallResult {
            action: AgentInstallAction::Installed,
            target,
        });
    };

    if meta.file_type().is_symlink() {
        std::fs::remove_file(&target)?;
        write_files()?;
        return Ok(AgentInstallResult {
            action: AgentInstallAction::Updated,
            target,
        });
    }

    let on_disk = std::fs::read_to_string(&target)?;
    let on_disk_hash = sha256_hex(on_disk.as_bytes());
    if on_disk_hash == desired_hash {
        return Ok(AgentInstallResult {
            action: AgentInstallAction::Unchanged,
            target,
        });
    }
    if !stamp.is_empty() && on_disk_hash == stamp {
        write_files()?;
        return Ok(AgentInstallResult {
            action: AgentInstallAction::Updated,
            target,
        });
    }

    Ok(AgentInstallResult {
        action: AgentInstallAction::KeptYours,
        target,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tempfile::tempdir;

    #[test]
    fn first_install_idempotent_update_and_user_edit_preservation() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let data = dir.path().join("data");
        let exe = "/usr/local/bin/kiro-desk";

        // 1. First install
        let r1 = install_agent_file_with_exe(&home, &data, exe).unwrap();
        assert_eq!(r1.action, AgentInstallAction::Installed);
        assert!(r1.target.exists());
        assert!(
            !std::fs::symlink_metadata(&r1.target)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // Verify JSON contents: no allowedTools/toolsSettings, proper mcpServers.kiro-desk
        let raw = std::fs::read_to_string(&r1.target).unwrap();
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        let obj = parsed.as_object().unwrap();
        assert!(!obj.contains_key("allowedTools"));
        assert!(!obj.contains_key("toolsSettings"));
        assert_eq!(parsed["name"], "kiro-desk");
        assert_eq!(parsed["mcpServers"]["kiro-desk"]["command"], exe);
        assert_eq!(
            parsed["mcpServers"]["kiro-desk"]["args"],
            serde_json::json!(["mcp"])
        );
        assert_eq!(parsed["mcpServers"]["kiro-desk"]["timeout"], 10000);
        assert_eq!(parsed["tools"], serde_json::json!(["*"]));
        assert_eq!(parsed["includeMcpJson"], true);
        assert!(parsed["prompt"].as_str().unwrap().contains("<identity>"));

        // 2. Second run is unchanged
        let r2 = install_agent_file_with_exe(&home, &data, exe).unwrap();
        assert_eq!(r2.action, AgentInstallAction::Unchanged);

        // 3. Shipped update (different exe path) overwrites when on-disk hash matches stamp
        let r3 = install_agent_file_with_exe(&home, &data, "/opt/kiro-desk/bin/kiro-desk").unwrap();
        assert_eq!(r3.action, AgentInstallAction::Updated);
        let updated: Value =
            serde_json::from_str(&std::fs::read_to_string(&r3.target).unwrap()).unwrap();
        assert_eq!(
            updated["mcpServers"]["kiro-desk"]["command"],
            "/opt/kiro-desk/bin/kiro-desk"
        );

        // 4. User-edited file is preserved when hash does not match stamp
        std::fs::write(&r3.target, r#"{"name":"kiro-desk","description":"mine"}"#).unwrap();
        let r4 = install_agent_file_with_exe(&home, &data, exe).unwrap();
        assert_eq!(r4.action, AgentInstallAction::KeptYours);
        assert!(
            std::fs::read_to_string(&r4.target)
                .unwrap()
                .contains("mine")
        );
    }

    #[cfg(unix)]
    #[test]
    fn replaces_dangling_symlink() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        let data = dir.path().join("data");
        let target = home.join(".kiro").join("agents").join("kiro-desk.json");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        symlink("/nonexistent/kiro-desk.json", &target).unwrap();

        let res = install_agent_file_with_exe(&home, &data, "/bin/kiro-desk").unwrap();
        assert_eq!(res.action, AgentInstallAction::Updated);
        assert!(
            !std::fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}
