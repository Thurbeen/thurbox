use std::collections::BTreeSet;

use fleet_api::harness::{claude_trust_dialog, codex_trust_dialog, copilot_trust_dialog, profile};
use fleet_api::screen::{Screen, ScreenState, bundled};
use serde::Deserialize;

macro_rules! fixtures {
    ($($harness:literal / $name:literal),* $(,)?) => {
        &[$(($harness, $name, include_str!(concat!("fixtures/screens/", $harness, "/", $name, ".toml")))),*]
    };
}

const FIXTURES: &[(&str, &str, &str)] = fixtures![
    "claude" / "idle",
    "claude" / "idle-after-turn",
    "claude" / "working",
    "claude" / "permission",
    "claude" / "login",
    "claude" / "trust",
    "claude" / "trust-folder",
    "claude" / "trust-folder-under-trusted-parent",
    "claude" / "trust-repository",
    "claude" / "trust-repository-and-home",
    "claude" / "trust-repository-narrow",
    "claude" / "trust-repository-short",
    "claude" / "trust-added-folder",
    "codex" / "idle",
    "codex" / "idle-after-deny",
    "codex" / "working",
    "codex" / "working-streaming",
    "codex" / "approval",
    "codex" / "trust",
    "copilot" / "idle",
    "copilot" / "idle-after-deny",
    "copilot" / "working",
    "copilot" / "permission",
    "copilot" / "folder-trust",
    "opencode" / "idle",
    "opencode" / "working",
    "opencode" / "permission",
    "pi" / "idle",
    "pi" / "retrying",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    state: ScreenState,
    rule: String,
    title: String,
    text: String,
}

#[test]
fn each_captured_screen_shows_its_state_through_its_rule() {
    let mut failed = Vec::new();
    for (harness, name, text) in FIXTURES {
        let f: Fixture = toml::from_str(text).unwrap_or_else(|e| panic!("{harness}/{name}: {e}"));
        let screen = Screen {
            text: f.text,
            title: f.title,
        };
        let seen = profile(harness)
            .screen_rules()
            .and_then(|rules| rules.evaluate(&screen));
        let got = seen.as_ref().map(|s| (s.state, s.rule.as_str()));
        if got != Some((f.state, f.rule.as_str())) {
            failed.push(format!(
                "{harness}/{name}: want {:?} by {}, got {got:?}",
                f.state, f.rule
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn a_dialog_is_seen_on_each_captured_dialog_and_on_no_other_screen() {
    for (harness, name, text) in FIXTURES {
        let f: Fixture = toml::from_str(text).expect("fixture");
        let screen = Screen {
            text: f.text,
            title: f.title,
        };
        let rules = profile(harness).screen_rules().expect("rules");
        assert_eq!(
            rules.shows_a_dialog(&screen),
            f.state == ScreenState::Blocked,
            "{harness}/{name}"
        );
    }
}

#[test]
fn an_answer_that_quotes_a_dialog_above_the_composer_is_not_a_dialog() {
    let rules = profile("claude").screen_rules().expect("rules");
    let quoted = Screen {
        text: "The test prints:\nDo you want to proceed?\nEsc to cancel\n\n────────\n❯ \n────────\n  auto mode on".into(),
        title: String::new(),
    };
    assert_eq!(
        rules.evaluate(&quoted).map(|s| s.state),
        Some(ScreenState::Blocked)
    );
    assert!(!rules.shows_a_dialog(&quoted));
}

#[test]
fn a_codex_answer_that_quotes_its_trust_dialog_is_not_a_dialog() {
    let rules = profile("codex").screen_rules().expect("rules");
    let quoted = Screen {
        text: "• Codex asks:\n  Trust this folder?\n  1. Trust and continue\n\n› Ask Codex to do anything\n\n  gpt-6-astra default · ~/t1\n  ? for shortcuts".into(),
        title: "codex".into(),
    };
    assert_eq!(
        rules.evaluate(&quoted).map(|s| s.state),
        Some(ScreenState::Idle)
    );
    assert!(!rules.shows_a_dialog(&quoted));
}

#[test]
fn every_bundled_rule_is_shown_by_a_captured_screen() {
    let covered: BTreeSet<String> = FIXTURES
        .iter()
        .map(|(_, _, text)| toml::from_str::<Fixture>(text).expect("fixture").rule)
        .collect();
    let uncovered: Vec<String> = bundled()
        .iter()
        .flat_map(|set| {
            set.rules
                .iter()
                .map(move |r| format!("{}/{}", set.name, r.id))
        })
        .filter(|id| !covered.contains(id))
        .collect();
    assert!(
        uncovered.is_empty(),
        "no captured screen shows {uncovered:?}"
    );
    assert!(!bundled().is_empty(), "Fleet ships screen rules");
}

#[test]
fn claude_asks_for_trust_on_each_captured_trust_dialog_and_on_no_other_screen() {
    let selected = |text: &str| text.lines().position(|l| l.trim_start().starts_with('❯'));
    for (harness, name, text) in FIXTURES.iter().filter(|(h, ..)| *h == "claude") {
        let f: Fixture = toml::from_str(text).expect("fixture");
        let row = selected(&f.text).unwrap_or(0);
        assert_eq!(
            claude_trust_dialog(&f.text, row),
            f.rule == "claude/trust",
            "{harness}/{name}"
        );
    }
    for other in OTHER_QUESTIONS {
        assert!(!claude_trust_dialog(other, selected(other).unwrap()));
        let screen = Screen {
            text: other.into(),
            title: String::new(),
        };
        let rules = profile("claude").screen_rules().expect("rules");
        assert_eq!(rules.evaluate(&screen), None, "{other}");
    }
}

type Matcher = fn(&str) -> bool;

#[test]
fn a_trust_dialog_is_one_only_while_no_composer_is_below_it() {
    let asks_for_trust: [(&str, &str, Matcher); 2] = [
        ("codex", "trust", codex_trust_dialog),
        ("copilot", "folder-trust", copilot_trust_dialog),
    ];
    for (harness, trust, asks) in asks_for_trust {
        let screens: Vec<(&str, Fixture)> = FIXTURES
            .iter()
            .filter(|(h, ..)| *h == harness)
            .map(|(_, name, text)| (*name, toml::from_str(text).expect("fixture")))
            .collect();
        let (_, dialog) = screens.iter().find(|(n, _)| *n == trust).expect("dialog");
        for (name, shown) in &screens {
            assert_eq!(asks(&shown.text), *name == trust, "{harness}/{name}");
            if shown.state == ScreenState::Blocked {
                continue;
            }
            let resumed = format!("{}{}", dialog.text, shown.text);
            assert!(!asks(&resumed), "{harness}: quoted above {name}");
            let started = format!("{}{}", shown.text, dialog.text);
            assert!(asks(&started), "{harness}: asked below {name}");
        }
    }
}

#[test]
fn both_recognisers_of_a_claude_trust_dialog_accept_the_same_footers() {
    let rules = profile("claude").screen_rules().expect("rules");
    for footer in [
        "Enter to confirm · Esc to cancel",
        "Enter to confirm · Esc to exit",
        "enter to confirm · esc to cancel",
        "enter to confirm · esc to exit",
        "enter to confirm · esc to disable",
    ] {
        let text = format!("────\n Trust it?\n ❯ No, exit\n   Yes, do\n {footer}\n");
        let by_rule = rules.evaluate(&Screen {
            text: text.clone(),
            title: String::new(),
        });
        assert_eq!(claude_trust_dialog(&text, 2), by_rule.is_some(), "{footer}");
        assert_eq!(by_rule.is_some(), !footer.ends_with("disable"), "{footer}");
    }
}

const OTHER_QUESTIONS: [&str; 5] = [
    NEW_MCP_SERVER,
    CUSTOM_API_KEY,
    EXTERNAL_IMPORTS,
    BYPASS_PERMISSIONS,
    MANAGED_SETTINGS,
];

const NEW_MCP_SERVER: &str = "\
────────────────────────────────────────
  New MCP server found in this project: x

  MCP servers may execute code or access system resources.

    Use this MCP server
    Use this and all future MCP servers in this project
  ❯ Continue without using this MCP server

  enter to confirm · esc to reject
";

const CUSTOM_API_KEY: &str = "\
────────────────────────────────────────
  Detected a custom API key in your environment

  Do you want to use this API key?

    Yes
  ❯ No (recommended)

  enter to confirm · esc to cancel
";

const EXTERNAL_IMPORTS: &str = "\
────────────────────────────────────────
  Allow external CLAUDE.md file imports?

  Important: Only use Claude Code with files you trust.

  ❯ No, disable external imports
    Yes, allow external imports

  enter to confirm · esc to disable
";

const BYPASS_PERMISSIONS: &str = "\
────────────────────────────────────────
  WARNING: Claude Code running in Bypass Permissions mode

  ❯ No, exit
    Yes, I accept

  enter to confirm · esc to cancel
";

const MANAGED_SETTINGS: &str = "\
────────────────────────────────────────
  Managed settings require approval

  ❯ No, exit Claude Code
    Yes, I trust these settings

  enter to confirm · esc to exit
";
