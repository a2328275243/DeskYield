//! Agent clients and worker families. Model providers are intentionally not guessed
//! from client names. A Claude-compatible endpoint still runs the Claude client.
use std::ffi::OsString;

pub const CLIENTS: &[&str] = &[
    "Codex",
    "Codex Desktop",
    "Claude Code",
    "OpenCode",
    "Gemini CLI",
    "DeepSeek Harness",
    "Qwen Code",
    "Kimi Code",
    "TRAE",
    "TRAE CLI",
    "CodeBuddy",
    "WorkBuddy",
    "Qoder",
    "Qoder CLI",
    "Lingma",
    "iFlow CLI",
    "ZCode",
    "CodeGeeX",
    "Baidu Comate",
    "Cursor",
    "Cursor Agent",
    "Windsurf",
    "Aider",
    "Antigravity",
    "Kiro",
    "Cline",
    "Copilot CLI",
    "Pi",
];

/// Exact npm entry points, including older distributions. Never match arbitrary
/// strings in prompts, interpreter switches, project paths or package arguments.
const ENTRIES: &[(&str, &[&str])] = &[
    (
        "DeepSeek Harness",
        &["@deepseek-ai/dsh/lib/bin.js", "deepseek-harness/lib/bin.js"],
    ),
    (
        "Qwen Code",
        &[
            "@qwen-code/qwen-code/cli-entry.js",
            "@qwen-code/qwen-code/cli.js",
            "@qwen-code/qwen-code/dist/index.js",
        ],
    ),
    (
        "CodeBuddy",
        &[
            "@tencent-ai/codebuddy-code/bin/codebuddy",
            "@tencent-ai/codebuddy-code/cli.js",
            "@tencent-ai/codebuddy-code/bin/codebuddy-lowmem",
            "@tencent-ai/codebuddy-code/bin/codebuddy-acp-server",
        ],
    ),
    (
        "Qoder CLI",
        &[
            "@qoder-ai/qodercli/bundle/qodercli.js",
            "@qoder-ai/qodercli/bundle/qoder-npm-dispatcher.cjs",
        ],
    ),
    ("iFlow CLI", &["@iflow-ai/iflow-cli/bundle/entry.js"]),
    ("Kimi Code", &["@moonshot-ai/kimi-code/dist/main.mjs"]),
    ("Codex", &["@openai/codex/bin/codex.js"]),
    (
        "Claude Code",
        &[
            "@anthropic-ai/claude-code/cli.js",
            "@anthropic-ai/claude-code/claude.js",
        ],
    ),
    (
        "Gemini CLI",
        &[
            "@google/gemini-cli/bundle/gemini.js",
            "@google/gemini-cli/dist/index.js",
        ],
    ),
    ("OpenCode", &["opencode-ai/bin/opencode"]),
    (
        "Copilot CLI",
        &["@github/copilot/index.js", "@github/copilot/npm-loader.js"],
    ),
    ("Pi", &["@mariozechner/pi-coding-agent/dist/cli.js"]),
];

pub fn runtime(exe: &str) -> bool {
    matches!(
        exe,
        "node" | "nodejs" | "bun" | "deno" | "python" | "python3" | "pythonw"
    ) || exe
        .strip_prefix("python3.")
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
}

fn entry(exe: &str, args: &[OsString]) -> Option<String> {
    if !runtime(exe) {
        return None;
    }
    for arg in args.iter().skip(1).take(12) {
        let raw = arg.to_str()?;
        if raw.starts_with('-') {
            // Only skip unambiguous interpreter flags. Refuse -e, -c,
            // --eval, --require, --import, or any option taking another token.
            if matches!(
                raw,
                "-u" | "-I"
                    | "-B"
                    | "-s"
                    | "--no-warnings"
                    | "--enable-source-maps"
                    | "--experimental-vm-modules"
                    | "--no-deprecation"
            ) || raw.starts_with("--max-old-space-size=")
            {
                continue;
            }
            return None;
        }
        if raw.len() > 4096 || raw.contains(['\n', '\r', '\0']) {
            return None;
        }
        let text = raw.replace('\\', "/").to_lowercase();
        if text.contains("/../") || text.contains("://") {
            return None;
        }
        return Some(text);
    }
    None
}

pub fn script_identity(exe: &str, args: &[OsString]) -> Option<&'static str> {
    let path = entry(exe, args)?;
    if exe.starts_with("python") {
        if path.ends_with("/site-packages/kimi_cli/__main__.py") {
            return Some("Kimi Code");
        }
        return None;
    }
    for (label, names) in ENTRIES {
        if names.iter().any(|name| {
            path.strip_suffix(*name)
                .is_some_and(|prefix| prefix.ends_with('/'))
        }) {
            return Some(label);
        }
    }
    None
}

/// For automatic controls and event provenance, expect the actual package
/// in an absolute installation path. A copy in an example or backup folder
/// may still be visible in the process tree, but cannot authorize changes.
#[cfg(any(windows, test))]
pub fn installed_script(exe: &str, args: &[OsString]) -> Option<&'static str> {
    let path = entry(exe, args)?;
    let bytes = path.as_bytes();
    if !(bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1..3) == Some(b":/"))
        || path[2..].contains(':')
        || path.contains("/./")
    {
        return None;
    }
    if exe.starts_with("python") {
        return script_identity(exe, args);
    }
    let (_, relative) = path.rsplit_once("/node_modules/")?;
    ENTRIES
        .iter()
        .find_map(|(client, entries)| entries.contains(&relative).then_some(*client))
}

/// A user may take over a GUI, terminal host or editor opened from an agent.
/// Neither provenance nor automatic scheduling follows those descendants.
pub fn interactive_boundary(exe: &str) -> bool {
    matches!(
        exe,
        "explorer"
            | "conhost"
            | "powershell_ise"
            | "windowsterminal"
            | "openconsole"
            | "wezterm-gui"
            | "alacritty"
            | "mintty"
            | "hyper"
            | "tabby"
            | "code"
            | "code - insiders"
            | "vscodium"
            | "devenv"
            | "idea64"
            | "pycharm64"
            | "webstorm64"
            | "rider64"
            | "clion64"
            | "goland64"
            | "studio64"
            | "sublime_text"
            | "notepad++"
            | "notepad"
            | "zed"
            | "obsidian"
            | "chrome"
            | "msedge"
            | "msedgewebview2"
            | "firefox"
            | "brave"
            | "opera"
            | "vivaldi"
            | "winword"
            | "excel"
            | "powerpnt"
            | "wps"
            | "et"
            | "wpp"
            | "cursor"
            | "windsurf"
            | "trae"
            | "trae cn"
            | "trae solo"
            | "trae solo cn"
            | "qoder"
            | "qoder cn"
            | "qoderwork"
            | "lingma"
            | "workbuddy"
            | "codebuddy cn"
            | "chatgpt"
            | "kiro"
            | "antigravity"
            | "deskyield"
            | "deskyield-capture"
            | "auditcheck"
            | "bridge"
    )
}

pub fn builtin(exe: &str, args: &[OsString], is_codex_host: bool) -> Option<&'static str> {
    match exe {
        "codex"
        | "codex-cli"
        | "codex-app"
        | "codex-x86_64-pc-windows-msvc"
        | "codex-x86_64-unknown-linux-musl"
        | "codex-aarch64-apple-darwin" => Some("Codex"),
        "chatgpt" if is_codex_host => Some("Codex Desktop"),
        "claude" | "claude-code" | "claude-code-acp" => Some("Claude Code"),
        "opencode" | "opencode-cli" | "opencode-desktop" | "opencode-windows-x64" => {
            Some("OpenCode")
        }
        "gemini" | "gemini-cli" => Some("Gemini CLI"),
        "cursor" => Some("Cursor"),
        "cursor-agent" => Some("Cursor Agent"),
        "windsurf" => Some("Windsurf"),
        "aider" | "aider-chat" => Some("Aider"),
        "dsh" | "deepseek-harness" | "deepseek harness" | "deepseek harness desktop" => {
            Some("DeepSeek Harness")
        }
        "copilot" | "copilot-cli" | "github-copilot-cli" => Some("Copilot CLI"),
        "antigravity" | "agy" => Some("Antigravity"),
        "qwen" | "qwen-code" => Some("Qwen Code"),
        "kimi" | "kimi-cli" | "kimi code" | "kimi-code" => Some("Kimi Code"),
        "trae" | "trae cn" | "trae solo" | "trae solo cn" => Some("TRAE"),
        "traecli" | "trae-cli" | "traex" => Some("TRAE CLI"),
        "codebuddy"
        | "codebuddy cn"
        | "codebuddy-code"
        | "codebuddy-cli"
        | "codebuddy-acp-server" => Some("CodeBuddy"),
        "workbuddy" | "workbuddy code" | "workbuddy-code" => Some("WorkBuddy"),
        "qoder" | "qoder cn" | "qoderwork" | "qoderwork cn" => Some("Qoder"),
        "qodercli" | "qodercli-cn" => Some("Qoder CLI"),
        "lingma" | "lingma-agent" | "tongyi lingma" => Some("Lingma"),
        "iflow" | "iflow-cli" => Some("iFlow CLI"),
        "zcode" => Some("ZCode"),
        "codegeex" | "codegeex-agent" => Some("CodeGeeX"),
        "comate" | "baidu comate" | "comate-cli" => Some("Baidu Comate"),
        "kiro" | "kiro-cli" => Some("Kiro"),
        "cline" => Some("Cline"),
        "pi-coding-agent" => Some("Pi"),
        _ if exe.starts_with("python") && args.get(1).and_then(|v| v.to_str()) == Some("-m") => {
            match args.get(2).and_then(|s| s.to_str()) {
                Some("kimi_cli") => Some("Kimi Code"),
                Some("aider") => Some("Aider"),
                _ => None,
            }
        }
        _ => script_identity(exe, args),
    }
}

/// Generic editors and desktop apps cannot establish a worker origin.
pub fn can_schedule_children(exe: &str, args: &[OsString]) -> bool {
    if runtime(exe) {
        return script_identity(exe, args).is_some()
            || (exe.starts_with("python") && builtin(exe, args, false).is_some());
    }
    matches!(
        exe,
        "codex"
            | "codex-cli"
            | "codex-x86_64-pc-windows-msvc"
            | "codex-x86_64-unknown-linux-musl"
            | "codex-aarch64-apple-darwin"
            | "claude-code"
            | "claude-code-acp"
            | "opencode"
            | "opencode-cli"
            | "cursor-agent"
            | "dsh"
            | "qwen"
            | "qwen-code"
            | "gemini-cli"
            | "gemini"
            | "qodercli"
            | "qodercli-cn"
            | "codebuddy-cli"
            | "codebuddy-code"
            | "iflow-cli"
            | "iflow"
            | "kimi-cli"
            | "kimi-code"
            | "aider"
            | "traecli"
            | "trae-cli"
            | "traex"
            | "copilot-cli"
            | "kiro-cli"
            | "comate-cli"
    )
}

/// Only explicit compute leaves can be paced. A shell, communication
/// service or generic interpreter is not a worker just because of its name.
pub fn compute_leaf(exe: &str, args: &[OsString]) -> bool {
    if matches!(
        exe,
        "rustc"
            | "cl"
            | "c1xx"
            | "cc1"
            | "cc1plus"
            | "clang"
            | "clang++"
            | "clang-cl"
            | "gcc"
            | "g++"
            | "lld"
            | "lld-link"
            | "zig"
            | "javac"
            | "esbuild"
            | "tsc"
            | "pytest"
            | "vitest"
            | "jest"
            | "csc"
            | "vbc"
            | "ninja"
            | "msbuild"
            | "webpack"
            | "swift-frontend"
    ) {
        return true;
    }
    if exe.starts_with("python") {
        return args.get(1).and_then(|s| s.to_str()) == Some("-m")
            && matches!(
                args.get(2).and_then(|s| s.to_str()),
                Some("pytest" | "compileall" | "unittest" | "build")
            );
    }
    if !matches!(exe, "node" | "nodejs" | "bun") {
        return false;
    }
    let Some(path) = entry(exe, args) else {
        return false;
    };
    [
        "/typescript/lib/tsc.js",
        "/typescript/bin/tsc",
        "/jest/bin/jest.js",
        "/jest-worker/build/workers/processchild.js",
        "/vitest/vitest.mjs",
        "/vitest/dist/workers/forks.js",
        "/webpack/bin/webpack.js",
        "/esbuild/bin/esbuild",
        "/rollup/dist/bin/rollup",
        "/terser/bin/terser",
    ]
    .iter()
    .any(|s| path.ends_with(s))
        || (path.ends_with("/vite/bin/vite.js") && args.iter().skip(2).any(|v| v == "build"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_scripts_must_be_direct_package_entries() {
        let classify = |script: &str| installed_script("node", &["node".into(), script.into()]);
        assert_eq!(
            classify(r"C:\tools\node_modules\@qwen-code\qwen-code\cli-entry.js"),
            Some("Qwen Code")
        );
        assert_eq!(
            classify(
                "D:/tools/node_modules/@a/cli/node_modules/@tencent-ai/codebuddy-code/bin/codebuddy"
            ),
            Some("CodeBuddy")
        );
        for path in [
            "./node_modules/@qwen-code/qwen-code/cli-entry.js",
            "C:/tools/node_modules/samples/@qwen-code/qwen-code/cli-entry.js",
            "C:/tools/@qwen-code/qwen-code/cli-entry.js",
            "C:/tools/node_modules/@qwen-code/qwen-code/cli-entry.js:other",
        ] {
            assert_eq!(classify(path), None)
        }
    }
    #[test]
    fn localized_clients_and_npm_wrappers() {
        let examples = [
            ("@deepseek-ai/dsh/lib/bin.js", "DeepSeek Harness"),
            ("@qwen-code/qwen-code/cli-entry.js", "Qwen Code"),
            ("@qwen-code/qwen-code/cli.js", "Qwen Code"),
            ("@tencent-ai/codebuddy-code/bin/codebuddy", "CodeBuddy"),
            ("@qoder-ai/qodercli/bundle/qodercli.js", "Qoder CLI"),
            ("@iflow-ai/iflow-cli/bundle/entry.js", "iFlow CLI"),
            ("@moonshot-ai/kimi-code/dist/main.mjs", "Kimi Code"),
            ("@google/gemini-cli/bundle/gemini.js", "Gemini CLI"),
            ("@openai/codex/bin/codex.js", "Codex"),
        ];
        for (script, provider) in examples {
            let p = format!("D:/tools/node_modules/{script}");
            assert_eq!(
                builtin("node", &["node".into(), p.clone().into()], false),
                Some(provider)
            );
            assert_eq!(
                builtin(
                    "node",
                    &["node".into(), "app.js".into(), p.clone().into()],
                    false
                ),
                None
            );
            assert_eq!(
                builtin(
                    "node",
                    &["node".into(), "-e".into(), p.clone().into()],
                    false
                ),
                None
            );
            assert_eq!(
                builtin("node", &["node".into(), format!("{p}.bak").into()], false),
                None
            );
        }
        for app in [
            "trae cn",
            "trae solo cn",
            "qoder cn",
            "kimi",
            "workbuddy",
            "zcode",
            "lingma",
            "deepseek harness",
            "traecli",
            "traex",
        ] {
            assert!(builtin(app, &[], false).is_some());
            assert!(!compute_leaf(app, &[]))
        }
        assert_eq!(
            builtin(
                "python",
                &["python".into(), "-m".into(), "kimi_cli".into()],
                false
            ),
            Some("Kimi Code")
        );
    }
    #[test]
    fn never_pace_servers_or_unknown_runtimes() {
        for name in [
            "claude",
            "dsh",
            "pwsh",
            "node",
            "python",
            "cmd",
            "conhost",
            "codex",
            "mcp",
            "windowsterminal",
        ] {
            assert!(!compute_leaf(name, &[]))
        }
        assert!(!compute_leaf(
            "node",
            &["node".into(), "mcp-server.mjs".into()]
        ));
        assert!(compute_leaf(
            "node",
            &[
                "node".into(),
                "/tmp/node_modules/typescript/lib/tsc.js".into()
            ]
        ));
        assert!(compute_leaf("rustc", &[]));
    }
}
