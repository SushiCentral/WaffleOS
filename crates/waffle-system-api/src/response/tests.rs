// SPDX-License-Identifier: Apache-2.0
use super::*;
use crate::packages::{InstalledQuery, PackageQuery};
use serde_json::{Value, json};

fn request(operation: Operation) -> Request {
    Request {
        version: API_VERSION,
        id: 0,
        operation,
    }
}

fn success(data: Value) -> Value {
    json!({"version":API_VERSION, "id":0, "outcome":{"status":"ok","data":data}})
}

fn accepted(op: &Operation, response: &Value) -> bool {
    decode_response(response.to_string().as_bytes(), &request(op.clone())).is_ok()
}

#[test]
fn rejects_unrelated_ambiguous_or_oversized_replies() {
    let health = Operation::Health {};
    let info = Operation::SystemInfo {};
    let mut reply = success(json!({"type":"health","version":"0.2.0","mutations_enabled":false}));
    assert!(accepted(&health, &reply));
    assert!(!accepted(&info, &reply));
    for (key, value) in [
        ("version", json!(1)),
        ("id", json!(1)),
        ("id", Value::Null),
        ("extra", json!(true)),
    ] {
        let mut bad = reply.clone();
        bad[key] = value;
        assert!(!accepted(&health, &bad));
    }
    let duplicate = reply.to_string().replace("\"id\":0", "\"id\":1,\"id\":0");
    let mut oversized = reply.to_string().into_bytes();
    oversized.resize(MAX_RESPONSE_BYTES, b' ');
    let req = request(health.clone());
    for frame in [duplicate.as_bytes(), &oversized] {
        assert!(matches!(
            decode_response(frame, &req),
            Err(WaffleError {
                code: ErrorCode::Io,
                ..
            })
        ));
    }
    reply["outcome"]["data"]["mutations_enabled"] = json!(true);
    assert!(!accepted(&health, &reply));
    assert!(accepted(
        &info,
        &success(
            json!({"type":"system_info","os":"linux","architecture":"x86_64","version":"0.2.0"})
        )
    ));
}

#[test]
fn accepts_only_safe_and_correlated_failures() {
    let op = Operation::Health {};
    let mut reply = json!({"version":API_VERSION,"id":null,"outcome":{"status":"error",
        "error":{"code":"unauthorized","message":"Access denied."}}});
    assert!(accepted(&op, &reply));
    reply["outcome"]["error"]["code"] = json!("backend_failure");
    assert!(!accepted(&op, &reply));
    reply["id"] = json!(0);
    assert!(accepted(&op, &reply));
    for value in [
        String::new(),
        "x".repeat(1025),
        "bad\nreply".into(),
        "\x1b[31m".into(),
    ] {
        reply["outcome"]["error"]["message"] = json!(value);
        assert!(!accepted(&op, &reply));
    }
}

#[test]
fn verifies_package_identity_and_partial_results() {
    let package =
        json!({"id":"core/bash","name":"bash","source":"system","scope":"system","origin":"core"});
    let metadata = Operation::Metadata {
        source: PackageSource::System,
        id: "core/bash".into(),
    };
    let mut reply = success(json!({"type":"metadata","package":package}));
    assert!(accepted(&metadata, &reply));
    for (key, value) in [
        ("origin", "other"),
        ("name", "fake"),
        ("scope", "user"),
        ("summary", "x\n"),
    ] {
        reply["outcome"]["data"]["package"] = package.clone();
        reply["outcome"]["data"]["package"][key] = json!(value);
        assert!(!accepted(&metadata, &reply));
    }
    reply["outcome"]["data"]["package"] = package.clone();
    assert!(!accepted(
        &Operation::Metadata {
            source: PackageSource::System,
            id: "extra/bash".into()
        },
        &reply
    ));
    let search = |source| Operation::Search {
        query: PackageQuery {
            query: "bash".into(),
            source,
        },
    };
    let failure =
        json!({"source":"flatpak","error":{"code":"backend_unavailable","message":"Unavailable."}});
    let mut results = json!({"candidates":[package],"failures":[failure],"truncated":false});
    let check = |source, results: &Value| {
        accepted(
            &search(source),
            &success(json!({"type":"search","results":results})),
        )
    };
    assert!(check(None, &results));
    assert!(!check(Some(PackageSource::System), &results));
    results["failures"] = json!([failure, failure]);
    assert!(!check(None, &results));
    results["failures"] = json!([failure]);
    results["failures"][0]["source"] = json!("system");
    assert!(!check(None, &results));
    results["failures"] = json!([]);
    assert!(check(Some(PackageSource::System), &results));
    assert!(!check(Some(PackageSource::Flatpak), &results));
    results["candidates"] = json!([package, package]);
    assert!(!check(None, &results));
}

#[test]
fn validates_page_length_offset_and_continuation_even_at_u32_max() {
    let check = |offset, results: &Value| {
        let op = Operation::Installed {
            query: InstalledQuery {
                source: None,
                offset,
                limit: 1,
            },
        };
        accepted(&op, &success(json!({"type":"installed","results":results})))
    };
    let package =
        json!({"source":"system","scope":"system","id":"bash","name":"bash","version":"1.0"});
    let mut results =
        json!({"packages":[package],"total":3,"offset":1,"next_offset":2,"failures":[]});
    assert!(check(1, &results));
    assert!(!check(0, &results));
    results["next_offset"] = json!(1);
    assert!(!check(1, &results));
    results["next_offset"] = Value::Null;
    assert!(!check(1, &results));
    results["total"] = json!(2);
    assert!(check(1, &results));
    results["packages"] = json!([]);
    assert!(!check(1, &results));
    results["offset"] = json!(u32::MAX);
    assert!(check(u32::MAX, &results));
}

#[test]
fn validates_native_catalogs_and_resolver_references() {
    let update =
        json!({"name":"bash","installed_version":"1","available_version":"2","ignored":false});
    let updates = Operation::Updates {};
    let list = |rows: Value, truncated: bool| {
        success(json!({"type":"updates","results":{"packages":rows,"truncated":truncated}}))
    };
    assert!(accepted(&updates, &list(json!([update]), false)));
    assert!(!accepted(&updates, &list(json!([update]), true)));
    assert!(!accepted(&updates, &list(json!([update, update]), false)));
    let mut flatpak = success(json!({"type":"flatpak_updates","results":{
        "packages":[{"id":"org.example.App/x86_64/stable","installed_commit_prefix":"012345abcdef",
        "available_commit_prefix":"abcdef012345"}],"truncated":false,"scope":"user","remote":"test"}}));
    assert!(accepted(&Operation::FlatpakUpdates {}, &flatpak));
    flatpak["outcome"]["data"]["results"]["packages"][0]["available_commit_prefix"] =
        json!("012345abcdef00");
    assert!(!accepted(&Operation::FlatpakUpdates {}, &flatpak));
    let mut preview = success(
        json!({"type":"upgrade_preview","preview":{"additions":[],"removals":[],"replacements":[]}}),
    );
    assert!(accepted(&Operation::UpgradePreview {}, &preview));
    preview["outcome"]["data"]["preview"]["replacements"] =
        json!([{"old_name":"a","new_name":"b"}]);
    assert!(!accepted(&Operation::UpgradePreview {}, &preview));
}

#[test]
fn exact_app_comparison_rejects_implicit_sources_and_incomplete_commits() {
    let id = "org.example.App/x86_64/stable";
    let op = Operation::FlatpakUpdateInfo { id: id.into() };
    let mut wire =
        json!({"version":API_VERSION,"id":1,"operation":{"type":"flatpak_update_info","id":id}});
    assert!(crate::decode_request(wire.to_string().as_bytes()).is_ok());
    for key in ["remote", "scope", "apply", "commit"] {
        wire["operation"][key] = json!("x");
        assert!(crate::decode_request(wire.to_string().as_bytes()).is_err());
        if let Some(fields) = wire["operation"].as_object_mut() {
            fields.remove(key);
        }
    }
    let reply = success(
        json!({"type":"flatpak_update_info","info":{"scope":"user","remote":"test","id":id,
        "installed_commit":"a".repeat(64),"available_commit":"a".repeat(64)}}),
    );
    assert!(accepted(&op, &reply));
    for (key, value) in [
        ("id", "org.example.Other/x86_64/stable"),
        ("remote", "--other"),
        ("installed_commit", "abcdeffedcba"),
        ("available_commit", ""),
    ] {
        let mut bad = reply.clone();
        bad["outcome"]["data"]["info"][key] = json!(value);
        assert!(!accepted(&op, &bad));
    }
}
