use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

fn isolated(program: &str) -> Command {
    let mut command = Command::new(program);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    command
}

fn git(root: &Path, args: &[&str]) {
    let output = isolated("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .expect("run git");
    assert!(output.status.success(), "{output:?}");
}

fn fixture() -> TempDir {
    let project = tempfile::tempdir().expect("create test project");
    let root = project.path();
    git(root, &["init", "-q"]);
    for dir in ["src", "tests"] {
        fs::create_dir(root.join(dir)).expect("create directory");
    }
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='cutoff'\nversion='0.1.0'\nedition='2024'\n",
    )
    .expect("manifest");
    fs::write(
        root.join("src/lib.rs"),
        "pub fn accept(x: i32) -> bool { x >= 0 && x <= 10 }\n",
    )
    .expect("lib");
    input(root, 0);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    project
}

fn input(root: &Path, x: i32) {
    fs::write(
        root.join("tests/limits.rs"),
        format!("#[test] fn accepts_limit() {{ assert!(cutoff::accept({x})); }}\n"),
    )
    .expect("test");
}

fn run(root: &Path, args: &[&str]) -> Output {
    isolated(env!("CARGO_BIN_EXE_cargo-kikime"))
        .current_dir(root)
        .arg("kikime")
        .args(args)
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .expect("run kikime")
}

#[test]
fn reports_loss_and_gain_even_when_the_total_stays_the_same() {
    let project = fixture();
    let root = project.path();
    input(root, 10);
    let before = fs::read(root.join("src/lib.rs")).expect("source");
    let out = run(root, &["diff", "--base", "HEAD", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).expect("structured report");
    assert_eq!(report["schema_version"], 1);
    let rows = report["mutations"].as_array().expect("mutations");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["change"], "lost");
    assert_eq!(rows[0]["before"][0], "cutoff::limits accepts_limit");
    assert_eq!(rows[0]["after"], serde_json::json!([]));
    assert_eq!(rows[1]["change"], "gained");
    assert_eq!(rows[1]["after"][0], "cutoff::limits accepts_limit");
    assert_eq!(fs::read(root.join("src/lib.rs")).expect("source"), before);
    assert!(!root.join("target").exists());
    assert!(!root.join("Cargo.lock").exists());
    let check = run(root, &["check"]);
    assert!(check.status.success(), "{check:?}");
    let text = String::from_utf8(check.stdout).expect("text");
    assert!(
        text.contains("SURVIVED") && text.contains("KILLED"),
        "{text}"
    );
}

#[test]
fn refuses_changed_production_code() {
    let project = fixture();
    fs::write(
        project.path().join("src/lib.rs"),
        "pub fn accept(_: i32) -> bool { true }",
    )
    .expect("source");
    let out = run(project.path(), &["diff", "--base", "HEAD"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("tests/"));
}

#[test]
fn rejects_empty_and_broken_baselines() {
    let project = fixture();
    let root = project.path();
    fs::write(root.join("tests/limits.rs"), "").expect("test");
    let empty = run(root, &["check"]);
    assert_eq!(empty.status.code(), Some(2), "{empty:?}");
    input(root, 11);
    let broken = run(root, &["check"]);
    assert_eq!(broken.status.code(), Some(2), "{broken:?}");
    assert!(String::from_utf8_lossy(&broken.stderr).contains("baseline"));
}

#[test]
fn replays_a_named_case_and_refuses_an_ambiguous_replacement() {
    let project = fixture();
    let root = project.path();
    fs::create_dir(root.join(".kikime")).expect("case directory");
    let path = root.join(".kikime/reject-zero.json");
    fs::write(
        &path,
        r#"{"file":"src/lib.rs","from":"x >= 0","to":"x >= 1"}"#,
    )
    .expect("case");
    let out = run(
        root,
        &["check", "--only", "reject-zero", "--format", "json"],
    );
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(report["mutations"].as_array().expect("rows").len(), 1);
    assert_eq!(report["mutations"][0]["change"], "killed");
    assert!(report["mutations"][0]["before"].is_null());
    fs::write(path, r#"{"file":"src/lib.rs","from":"x","to":"y"}"#).expect("case");
    let out = run(root, &["check"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("multiple locations"));
}
