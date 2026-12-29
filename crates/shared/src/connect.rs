//! 「LLM 連携」の画面に出す、AI エージェント（WebMCP）のつなぎ方（#125）。
//!
//! Claude Code と GitHub Copilot は、ブラウザーの中のツールを直接は呼べない。Google の Chrome DevTools MCP が
//! 専用のブラウザーを開き、そのページの WebMCP のツールを取り次ぐ（WebMCP はこのブラウザーでは初めから有効になる）。

/// 案内する AI エージェント。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Client {
    #[default]
    ClaudeCode,
    CopilotCli,
    VsCode,
}

const BRIDGE: &str = "npx -y chrome-devtools-mcp@latest --categoryExperimentalWebmcp=true --chromeArg=--enable-features=WebMCP";

impl Client {
    pub const ALL: [Client; 3] = [Self::ClaudeCode, Self::CopilotCli, Self::VsCode];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::CopilotCli => "Copilot CLI",
            Self::VsCode => "VS Code の Copilot",
        }
    }

    /// 設定をどこに入れるか
    pub fn setup_step(self) -> &'static str {
        match self {
            Self::ClaudeCode | Self::CopilotCli => {
                "ターミナルで次を 1 回だけ実行します（Node.js と Google Chrome が要ります）"
            }
            Self::VsCode => {
                "作業フォルダーの .vscode/mcp.json に次を保存します（Node.js と Google Chrome が要ります）"
            }
        }
    }
}

/// 設定のコマンド、または設定ファイルの中身。
pub fn setup_code(c: Client) -> String {
    match c {
        Client::ClaudeCode => format!("claude mcp add yomu-browser --scope user -- {BRIDGE}"),
        Client::CopilotCli => format!("copilot mcp add yomu-browser -- {BRIDGE}"),
        Client::VsCode => {
            let args: Vec<&str> = BRIDGE.split(' ').skip(1).collect();
            let v = serde_json::json!({
                "servers": { "yomu-browser": { "command": "npx", "args": args } }
            });
            serde_json::to_string_pretty(&v).unwrap_or_default()
        }
    }
}

/// つながったかを確かめる、最初の頼み方（読むだけ）。
pub fn first_prompt(origin: &str) -> String {
    format!(
        "yomu-browser で {origin} を開いてください。ログインの画面なら、私がログインするまで待ってください。\n\
         開けたら、ページの WebMCP のツール yomu_read_sheaf を使って、任されている Sheaf の一覧を教えてください。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://mac.example.ts.net";

    #[test]
    fn every_client_starts_the_same_bridge_with_webmcp_turned_on() {
        for c in Client::ALL {
            let code = setup_code(c);
            for s in [
                "chrome-devtools-mcp@latest",
                "categoryExperimentalWebmcp=true",
                "--enable-features=WebMCP",
            ] {
                assert!(code.contains(s), "{c:?}: {s}");
            }
        }
        assert!(setup_code(Client::ClaudeCode).starts_with("claude mcp add "));
        assert!(setup_code(Client::CopilotCli).starts_with("copilot mcp add "));
        let v: serde_json::Value = serde_json::from_str(&setup_code(Client::VsCode)).unwrap();
        assert_eq!(v["servers"]["yomu-browser"]["command"], "npx");
    }

    #[test]
    fn the_first_request_opens_this_server_and_reads_only() {
        let p = first_prompt(URL);
        assert!(p.contains(URL) && p.contains("yomu_read_sheaf"));
        assert!(!p.contains("yomu_update_sheaf"));
    }
}
