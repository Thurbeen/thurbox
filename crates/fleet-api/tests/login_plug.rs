use fleet_api::harness::{CheckAnswer, Profiles, parse};
use fleet_api::signal::{Reported, Signal, State};
use serde_json::json;

#[test]
fn claude_auth_status_is_read_from_its_json_and_never_from_its_exit_code() {
    let check = Profiles::bundled().get("claude").login.check.unwrap();
    assert_eq!(
        check.read(
            Some(0),
            r#"{"loggedIn":true,"authMethod":"claude.ai","loginExpiresAt":"2026-12-31T07:47:37.906Z"}"#,
            ""
        ),
        CheckAnswer::LoggedIn {
            ends_at: Some(1_798_703_257_906)
        }
    );
    assert_eq!(
        check.read(
            Some(1),
            r#"{"loggedIn":false,"authMethod":"none","loginExpiresAt":null}"#,
            ""
        ),
        CheckAnswer::LoggedOut
    );
    assert_eq!(
        check.read(Some(0), r#"{"loggedIn":true,"loginExpiresAt":null}"#, ""),
        CheckAnswer::LoggedIn { ends_at: None }
    );
    for blind in [
        "Updating Claude Code…",
        "",
        "[1]",
        r#"{"loggedIn":"yes"}"#,
        r#"{"loggedIn":true,"loginExpiresAt":"soon"}"#,
    ] {
        assert!(
            matches!(check.read(Some(1), blind, ""), CheckAnswer::Blind { .. }),
            "{blind:?} is blind, not logged out"
        );
    }
}

#[test]
fn a_blind_reason_quotes_nothing_the_agent_printed() {
    let check = Profiles::bundled().get("claude").login.check.unwrap();
    let CheckAnswer::Blind { why } = check.read(
        Some(0),
        r#"{"loggedIn":true,"loginExpiresAt":"<!channel>"}"#,
        "",
    ) else {
        panic!("blind")
    };
    assert!(!why.contains("channel"), "{why}");
}

#[test]
fn codex_login_status_needs_both_its_exit_code_and_its_words() {
    let check = Profiles::bundled().get("codex").login.check.unwrap();
    assert_eq!(
        check.read(Some(0), "", "Logged in using ChatGPT"),
        CheckAnswer::LoggedIn { ends_at: None }
    );
    assert_eq!(
        check.read(Some(1), "", "Not logged in"),
        CheckAnswer::LoggedOut
    );
    let broken_config =
        "Error loading configuration: CODEX_HOME points to \"/x\", but that path does not exist";
    assert!(matches!(
        check.read(Some(1), "", broken_config),
        CheckAnswer::Blind { .. }
    ));
}

#[test]
fn a_turn_failure_counts_only_for_an_error_type_the_plug_lists() {
    let profile = Profiles::bundled().get("claude-code");
    let signal = |state, payload: serde_json::Value| {
        Signal::from_hook_with(5, state, Some(&payload), &profile.payload)
            .with_login_failure(&profile.login, Some(&payload))
    };
    let failed = signal(
        State::Blocked,
        json!({"hook_event_name":"StopFailure","error":"authentication_failed","last_assistant_message":"Login reached its time limit · Please run /login"}),
    );
    assert_eq!(failed.login.as_deref(), Some("authentication_failed"));
    for other in [
        json!({"error":"rate_limit"}),
        json!({"error":"<!channel> run this"}),
        json!({"error":7}),
        json!({}),
    ] {
        assert_eq!(signal(State::Blocked, other).login, None);
    }
    assert_eq!(
        signal(State::Idle, json!({"error":"authentication_failed"})).login,
        None,
        "only a blocked report carries a login failure"
    );
}

#[test]
fn the_last_report_says_whether_the_login_stopped_the_agent() {
    let failed = r#"{"at":5,"state":"blocked","login":"authentication_failed","seq":1}"#;
    let r = Reported::fold(failed);
    assert_eq!(r.stopped_by_login().map(|f| f.at), Some(5));
    let r = Reported::fold(&format!(
        "{failed}\n{}",
        r#"{"at":9,"state":"prompt","seq":80}"#
    ));
    assert_eq!(r.stopped_by_login(), None);
}

#[test]
fn the_claude_profile_maps_stop_failure_by_error_type() {
    let argv = Profiles::bundled()
        .get("claude")
        .launch(&[], None, &[])
        .unwrap();
    let settings: serde_json::Value = serde_json::from_str(&argv[2]).unwrap();
    let failure = &settings["hooks"]["StopFailure"];
    assert_eq!(
        failure[0]["matcher"],
        "authentication_failed|oauth_org_not_allowed|account_on_hold|billing_error|cloud_credential_error"
    );
    assert!(
        failure[0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .starts_with("fleet signal blocked")
    );
    assert!(
        failure[1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .starts_with("fleet signal idle")
    );
    let plug = Profiles::bundled().get("claude").login;
    let listed: Vec<&str> = failure[0]["matcher"].as_str().unwrap().split('|').collect();
    assert_eq!(
        plug.failure.unwrap().values,
        listed,
        "the hook's matcher and the plug's allowlist are one set"
    );
}

#[test]
fn a_plug_is_refused_when_its_parts_do_not_fit() {
    let base = "name = \"x\"\nprogram = \"x\"\nauthority = \"full\"\n";
    for (plug, why) in [
        (
            "[login.failure]\nfield = \"error\"\nvalues = [\"auth\"]\n",
            "needs login.probe",
        ),
        (
            "[login.failure]\nfield = \"error\"\nvalues = [\"Auth Failed\"]\n[login.probe]\nargs = [\"x\"]\n",
            "not an error type",
        ),
        ("[login.check]\nargs = [\"x\"]\n", "give one form"),
        (
            "[login]\nwarn_days = 3\n[login.check]\nargs = [\"x\"]\nlogged_in = { exit = 0, says = \"in\" }\nlogged_out = { exit = 1, says = \"out\" }\n",
            "needs login.check.json.ends_at",
        ),
        ("[login.probe]\nargs = []\n", "names no program"),
    ] {
        let err = parse(&format!("{base}{plug}")).unwrap_err();
        assert!(err.contains(why), "{err}");
    }
    assert!(Profiles::bundled().get("pi").login.is_empty());
}
