// Claude Code keeps the last of several `--settings`, so its hooks are one.
pub const CLAUDE: &str = r#"
name = "claude"
program = "claude"
aliases = ["claude-code"]
authority = "full"

[launch]
args = [
  "--settings",
  '{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"fleet signal idle 2>/dev/null || true"}]}],"UserPromptSubmit":[{"hooks":[{"type":"command","command":"fleet signal prompt 2>/dev/null || true"}]}],"PreToolUse":[{"hooks":[{"type":"command","command":"fleet signal working 2>/dev/null || true"}]}],"Notification":[{"matcher":"permission_prompt","hooks":[{"type":"command","command":"fleet signal blocked 2>/dev/null || true"}]}],"Stop":[{"hooks":[{"type":"command","command":"fleet signal idle 2>/dev/null || true"}]}],"StopFailure":[{"matcher":"authentication_failed|oauth_org_not_allowed|account_on_hold|billing_error|cloud_credential_error","hooks":[{"type":"command","command":"fleet signal blocked 2>/dev/null || true"}]},{"matcher":"rate_limit|invalid_request|model_not_found|server_error|max_output_tokens|unknown","hooks":[{"type":"command","command":"fleet signal idle 2>/dev/null || true"}]}]}}',
]
add_dir = "--add-dir"
env = { CLAUDE_CODE_MESSAGING_SOCKET = "" }

[resume]
args = ["{program}", "{launch_args}", "--resume", "{conversation}"]

[trust]
mode = "dialog"

[payload]
prompt = ["prompt"]
conversation = ["session_id"]
paste = "pasted_content"
command_prefix = "/"

[inbox]
address = "CLAUDE_CODE_MESSAGING_SOCKET"
args = ["fleet", "inbox-post", "{address}", "--", "{text}"]

[login]
warn_days = 10

[login.check]
args = ["claude", "auth", "status"]
json = { logged_in = "loggedIn", ends_at = "loginExpiresAt" }

[login.failure]
field = "error"
values = ["authentication_failed", "oauth_org_not_allowed", "account_on_hold", "billing_error", "cloud_credential_error"]

[login.probe]
args = ["claude", "-p", "--model", "haiku", "--no-session-persistence", "--output-format", "json", "Reply with OK."]

[telemetry]
env = { CLAUDE_CODE_ENABLE_TELEMETRY = "1", OTEL_METRICS_EXPORTER = "otlp", OTEL_LOGS_EXPORTER = "otlp", OTEL_EXPORTER_OTLP_ENDPOINT = "{endpoint}", OTEL_EXPORTER_OTLP_PROTOCOL = "{protocol}", OTEL_EXPORTER_OTLP_HEADERS = "{headers}", OTEL_SERVICE_NAME = "claude", OTEL_RESOURCE_ATTRIBUTES = "{resource}" }
"#;

// Codex splits a dotted `-c` key on every `.` and reads no `OTEL_EXPORTER_OTLP_*` variable.
// Its update check asks a person on a full screen before the session starts.
pub const CODEX: &str = r#"
name = "codex"
program = "codex"
authority = "partial"

[launch]
args = ["-c", 'notify=["fleet","signal","idle"]', "-c", "check_for_update_on_startup=false"]
add_dir = "--add-dir"

[resume]
args = ["{program}", "resume", "{conversation}", "{launch_args}"]

[trust]
mode = "launch-override"
args = ["-c", 'projects={"{root}"={trust_level="trusted"}}']
settings = [".codex"]

[payload]
prompt = ["input-messages"]
conversation = ["thread-id"]

[inbox]
args = ["{program}", "queue", "--thread", "{conversation}", "--message={text}"]

[login.check]
args = ["codex", "login", "status"]
logged_in = { exit = 0, says = "Logged in" }
logged_out = { exit = 1, says = "Not logged in" }

[login.probe]
args = ["codex", "exec", "--ephemeral", "--skip-git-repo-check", "Reply with OK."]

[telemetry]
args = [
  "-c", 'otel.exporter={otlp-http={endpoint="{endpoint}/v1/logs",protocol="binary"}}',
  "-c", 'otel.trace_exporter={otlp-http={endpoint="{endpoint}/v1/traces",protocol="binary"}}',
  "-c", 'otel.metrics_exporter={otlp-http={endpoint="{endpoint}/v1/metrics",protocol="binary"}}',
]
env = { OTEL_RESOURCE_ATTRIBUTES = "{resource}" }
"#;

// pi asks for trust in a directory with project resources unless `--approve` is given.
pub const PI: &str = r#"
name = "pi"
program = "pi"
authority = "full"

[launch]
args = ["-e", "{asset:fleet-pi.ts}"]

[resume]
args = ["{program}", "{launch_args}", "--session", "{conversation}"]

[trust]
mode = "launch-override"
args = ["--approve"]
settings = [".pi"]
changed_args = ["--no-approve"]

[payload]
prompt = ["prompt"]
conversation = ["session_id"]
"#;

// opencode's shared background server runs with another environment and loads no plugin.
pub const OPENCODE: &str = r#"
name = "opencode"
program = "opencode"
authority = "full"

[launch]
args = ["--standalone"]
env = { OPENCODE_CONFIG_CONTENT = '{"plugins":["{asset:fleet-opencode}"]}' }

[resume]
args = ["{program}", "{launch_args}", "--session", "{conversation}"]

[payload]
prompt = ["prompt"]
conversation = ["session_id"]

[telemetry]
env = { OTEL_EXPORTER_OTLP_ENDPOINT = "{endpoint}", OTEL_EXPORTER_OTLP_HEADERS = "{headers}", OTEL_RESOURCE_ATTRIBUTES = "{resource}" }
"#;

// kilo's background daemon runs with another environment; `KILO_NO_DAEMON` keeps the server in-process.
pub const KILO: &str = r#"
name = "kilo"
program = "kilo"
authority = "full"

[launch]
env = { KILO_CONFIG_CONTENT = '{"plugin":["{asset:fleet-kilo/index.js}"]}', KILO_TUI_CONFIG = "{asset:fleet-kilo/tui.json}", KILO_NO_DAEMON = "1" }

[resume]
args = ["{program}", "{launch_args}", "--session", "{conversation}"]

[payload]
prompt = ["prompt"]
conversation = ["session_id"]
"#;

pub const OMP: &str = r#"
name = "omp"
program = "omp"
authority = "full"

[launch]
args = ["-e", "{asset:fleet-omp.ts}"]
env = { OMP_SKIP_SETUP = "1" }
add_dir = "--add-dir"

[resume]
args = ["{program}", "{launch_args}", "--resume", "{conversation}"]

[payload]
prompt = ["prompt"]
conversation = ["session_id"]

[telemetry]
env = { OTEL_EXPORTER_OTLP_ENDPOINT = "{endpoint}", OTEL_EXPORTER_OTLP_PROTOCOL = "{protocol}", OTEL_EXPORTER_OTLP_HEADERS = "{headers}", OTEL_SERVICE_NAME = "omp", OTEL_RESOURCE_ATTRIBUTES = "{resource}" }
"#;

// qwen derives its system defaults path from its system settings path when none is given.
pub const QWEN: &str = r#"
name = "qwen"
program = "qwen"
authority = "full"

[launch]
env = { QWEN_CODE_SYSTEM_DEFAULTS_PATH = "{asset:fleet-qwen.json}" }
add_dir = "--add-dir"

[resume]
args = ["{program}", "{launch_args}", "--resume", "{conversation}"]

[payload]
prompt = ["prompt"]
conversation = ["session_id"]

[telemetry]
env = { QWEN_TELEMETRY_ENABLED = "true", QWEN_TELEMETRY_OTLP_ENDPOINT = "{endpoint}", QWEN_TELEMETRY_OTLP_PROTOCOL = "http", QWEN_TELEMETRY_LOG_PROMPTS = "false", OTEL_EXPORTER_OTLP_HEADERS = "{headers}", OTEL_SERVICE_NAME = "qwen", OTEL_RESOURCE_ATTRIBUTES = "{resource}" }
"#;

// Copilot runs `permissionRequest` for every permission check, an allowed one included.
pub const COPILOT: &str = r#"
name = "copilot"
program = "copilot"
authority = "full"

[launch]
args = ["--plugin-dir", "{asset:fleet-copilot}"]
add_dir = "--add-dir"

[resume]
args = ["{program}", "{launch_args}", "--resume", "{conversation}"]

[trust]
mode = "dialog"

[payload]
prompt = ["prompt"]
conversation = ["sessionId"]

[telemetry]
env = { COPILOT_OTEL_ENABLED = "true", OTEL_EXPORTER_OTLP_ENDPOINT = "{endpoint}", OTEL_EXPORTER_OTLP_PROTOCOL = "{protocol}", OTEL_EXPORTER_OTLP_HEADERS = "{headers}", OTEL_SERVICE_NAME = "copilot", OTEL_RESOURCE_ATTRIBUTES = "{resource}" }
"#;

// Kimi reads hooks only from its own `config.toml`; no flag or variable adds any at launch.
pub const KIMI: &str = r#"
name = "kimi"
program = "kimi"
authority = "full"

[launch]
add_dir = "--add-dir"

[resume]
args = ["{program}", "{launch_args}", "--session", "{conversation}"]

[payload]
prompt = ["prompt"]
conversation = ["session_id"]

[install]
version = 1
dir_env = ["KIMI_CODE_HOME"]
dir = "~/.kimi-code"

[[install.blocks]]
path = "config.toml"
text = '''
[[hooks]]
event = "SessionStart"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal idle --harness kimi 2>/dev/null || true'
timeout = 10

[[hooks]]
event = "UserPromptSubmit"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal prompt --harness kimi 2>/dev/null || true'
timeout = 10

[[hooks]]
event = "PreToolUse"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal working --harness kimi 2>/dev/null || true'
timeout = 10

[[hooks]]
event = "PermissionRequest"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal blocked --harness kimi 2>/dev/null || true'
timeout = 10

[[hooks]]
event = "PermissionResult"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal working --harness kimi 2>/dev/null || true'
timeout = 10

[[hooks]]
event = "Stop"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal idle --harness kimi 2>/dev/null || true'
timeout = 10

[[hooks]]
event = "StopFailure"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal idle --harness kimi 2>/dev/null || true'
timeout = 10

[[hooks]]
event = "Interrupt"
command = '[ -z "$FLEET_SIGNAL_FILE" ] || fleet signal idle --harness kimi 2>/dev/null || true'
timeout = 10
'''
"#;

pub const ALL: &[&str] = &[CLAUDE, CODEX, PI, OPENCODE, KILO, OMP, QWEN, COPILOT, KIMI];
