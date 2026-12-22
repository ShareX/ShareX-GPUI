//! `OAuth2Token.scope` and `token_type` in `UploadersConfig.json` round-trip the way C# ShareX writes them
//! (SC-01): a JSON `null` saves back as `null`, an empty string as `""`, a value as itself, and a missing
//! key keeps the empty-string default it has always had.

use serde_json::Value;
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};

fn after_round_trip(input: &str, field: &str) -> Value {
    let token: OAuth2Token = serde_json::from_str(input).expect("OAuth2Token deserializes");
    let written = serde_json::to_string(&token).expect("OAuth2Token serializes");
    let written: Value = serde_json::from_str(&written).expect("the written JSON parses");
    written[field].clone()
}

#[test]
fn a_json_null_round_trips_as_null() {
    for field in ["scope", "token_type"] {
        let input = format!(r#"{{"{field}": null}}"#);
        assert_eq!(after_round_trip(&input, field), Value::Null, "{field}");
    }
}

#[test]
fn an_empty_string_round_trips_as_an_empty_string() {
    for field in ["scope", "token_type"] {
        let input = format!(r#"{{"{field}": ""}}"#);
        assert_eq!(after_round_trip(&input, field), Value::String(String::new()), "{field}");
    }
}

#[test]
fn a_value_round_trips_as_itself() {
    for field in ["scope", "token_type"] {
        let input = format!(r#"{{"{field}": "x"}}"#);
        assert_eq!(after_round_trip(&input, field), Value::String("x".into()), "{field}");
    }
}

#[test]
fn a_missing_key_keeps_its_empty_string_default() {
    for field in ["scope", "token_type"] {
        assert_eq!(after_round_trip("{}", field), Value::String(String::new()), "{field}");
    }
    assert_eq!(OAuth2Token::default().scope, Some(String::new()));
    assert_eq!(OAuth2Token::default().token_type, Some(String::new()));
}

#[test]
fn null_survives_inside_an_account() {
    let info: OAuth2Info =
        serde_json::from_str(r#"{"Client_ID":"c","Token":{"scope":null,"token_type":null}}"#).unwrap();
    let written = serde_json::to_value(&info).unwrap();
    assert_eq!(written["Token"]["scope"], Value::Null);
    assert_eq!(written["Token"]["token_type"], Value::Null);
}

mod proof {
    use serde_json::Value;
    use sharex_uploaders::oauth::{OAuth2ChallengeMethod, OAuth2Info, OAuth2ProofKey, legacy_file_guard};

    const FAKE: &str = r#"{"Client_ID":"id","Client_Secret":"","Token":null,"Proof":{"CodeVerifier":"fake-verifier-0001","CodeChallenge":"fake-challenge-0002","ChallengeMethod":"S256"}}"#;

    fn legacy_out(info: &OAuth2Info) -> Value {
        let _g = legacy_file_guard();
        serde_json::to_value(info).unwrap()
    }

    #[test]
    fn legacy_proof_round_trips_unchanged_in_the_legacy_file() {
        let info: OAuth2Info = serde_json::from_str(FAKE).unwrap();
        let want: Value = serde_json::from_str(FAKE).unwrap();
        assert_eq!(legacy_out(&info)["Proof"], want["Proof"]);
    }

    #[test]
    fn legacy_proof_null_and_missing_key_are_kept_as_they_were() {
        let null: OAuth2Info = serde_json::from_str(r#"{"Proof":null}"#).unwrap();
        assert_eq!(legacy_out(&null).get("Proof"), Some(&Value::Null));
        let missing: OAuth2Info = serde_json::from_str(r#"{"Client_ID":"id"}"#).unwrap();
        assert!(legacy_out(&missing).get("Proof").is_none());
    }

    #[test]
    fn legacy_proof_is_not_written_to_rust_settings_and_not_shown_by_debug() {
        let info: OAuth2Info = serde_json::from_str(FAKE).unwrap();
        assert!(serde_json::to_value(&info).unwrap().get("Proof").is_none());
        assert!(!format!("{info:?}").contains("fake-verifier-0001"));
    }

    #[test]
    fn debug_never_shows_the_verifier() {
        let key = OAuth2ProofKey::from_verifier("fake-verifier-0003", OAuth2ChallengeMethod::Sha256);
        let key_debug = format!("{key:?}");
        assert!(!key_debug.contains("fake-verifier-0003"));
        assert!(key_debug.contains("<redacted>"));
        assert!(key_debug.contains(&key.code_challenge));
        let mut info = OAuth2Info::default();
        info.proof = Some(key);
        assert!(!format!("{info:?}").contains("fake-verifier-0003"));
    }

    #[test]
    fn onedrive_proof_survives_an_uploaders_config_load_and_save() {
        for proof in [r#"{"CodeVerifier":"fake-verifier-0001","CodeChallenge":"fake-challenge-0002","ChallengeMethod":"S256"}"#, "null"] {
            let text = format!(r#"{{"OneDriveV2OAuth2Info":{{"Client_ID":"id","Proof":{proof}}}}}"#);
            let config: sharex_uploaders::UploadersConfig = serde_json::from_str(&text).unwrap();
            let written = {
                let _g = legacy_file_guard();
                serde_json::to_value(&config).unwrap()
            };
            let want: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(written["OneDriveV2OAuth2Info"]["Proof"], want["OneDriveV2OAuth2Info"]["Proof"]);
            assert!(serde_json::to_value(&config).unwrap()["OneDriveV2OAuth2Info"].get("Proof").is_none());
        }
    }

    #[test]
    fn a_onedrive_instance_snapshot_has_no_proof() {
        let text = r#"{"OneDriveV2OAuth2Info":{"Client_ID":"id","Proof":{"CodeVerifier":"fake-verifier-0001"}}}"#;
        let config: sharex_uploaders::UploadersConfig = serde_json::from_str(text).unwrap();
        let snap = sharex_uploaders::instances::snapshot_settings_from_config("OneDrive", &config);
        assert!(snap["OneDriveV2OAuth2Info"].get("Proof").is_none());
        assert!(!snap.to_string().contains("fake-verifier-0001"));
    }
}
