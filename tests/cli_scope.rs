use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_instrument-rs"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn path_filter_limits_the_report_and_preview() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("api.rs"), "fn request() {}\n").unwrap();
    fs::write(root.join("admin.rs"), "fn maintain() {}\n").unwrap();
    let output = run(root, &["--filter-path", r"api\.rs$", "--format", "json"]);
    assert!(output.status.success(), "{output:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["stats"]["total_files"], 1);
    let preview = run(root, &["--filter-path", r"api\.rs$", "--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert_eq!(
        fs::read_to_string(root.join("api.rs")).unwrap(),
        "fn request() {}\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("admin.rs")).unwrap(),
        "fn maintain() {}\n"
    );
    for pattern in ["[", "no-such-file"] {
        let output = run(root, &["--filter-path", pattern, "--fix"]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--filter-path"));
    }
}

#[test]
fn invalid_thresholds_fail_before_analysis() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["--threshold", "NaN"][..],
        &["--threshold", "1.1"],
        &["check", "--threshold", "NaN"],
        &["check", "--threshold", "101"],
    ] {
        let output = run(dir.path(), args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("--threshold"));
    }
}

#[test]
fn trace_then_preview_fix_and_recheck_a_handler() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = r#"fn routes() {
    Router::new().route(
        "/todo",
        get(list),
    ).route("/other", get(list));
}
fn list() { lookup(); }
fn lookup() {}
fn unrelated() { helper(); }
fn helper() {}
"#;
    fs::write(root.join("api.rs"), original).unwrap();
    let other = "fn routes() { Router::new().route(\"/x\", get(other)); }\nfn other() {}\n";
    fs::write(root.join("other.rs"), other).unwrap();

    let trace = run(
        root,
        &[
            "--filter-path",
            "api.rs",
            "--trace-from-endpoints",
            "--format",
            "mermaid",
        ],
    );
    let graph = String::from_utf8(trace.stdout).unwrap();
    assert!(trace.status.success(), "{:?}", trace.stderr);
    assert!(graph.contains("GET /todo"), "{graph}");
    assert!(graph.contains("api_list --> api_lookup"), "{graph}");
    assert!(!graph.contains("unrelated"), "{graph}");

    let args = [
        "check",
        "--filter-path",
        "api.rs",
        "--threshold",
        "100",
        "--format",
        "json",
    ];
    let before = run(root, &args);
    assert_eq!(before.status.code(), Some(1));
    let preview = run(root, &["--filter-path", "api.rs", "--dry-run", "--backup"]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("tracing::instrument"));
    assert_eq!(fs::read_to_string(root.join("api.rs")).unwrap(), original);
    assert!(!root.join("api.rs.bak").exists());

    let fix = run(root, &["--filter-path", "api.rs", "--fix", "--backup"]);
    assert!(fix.status.success(), "{fix:?}");
    let updated = fs::read_to_string(root.join("api.rs")).unwrap();
    assert_eq!(
        updated.matches("#[tracing::instrument(").count(),
        1,
        "{updated}"
    );
    assert!(updated.contains("skip_all)]\nfn list()"), "{updated}");
    assert_eq!(
        fs::read_to_string(root.join("api.rs.bak")).unwrap(),
        original
    );
    assert_eq!(fs::read_to_string(root.join("other.rs")).unwrap(), other);

    let check = run(root, &args);
    assert!(check.status.success(), "{check:?}");
    let report: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(report["passed"], true);
    assert!(
        run(root, &["--filter-path", "api.rs", "--fix"])
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(root.join("api.rs")).unwrap(), updated);
}

#[test]
fn limits_apply_across_files_and_invalid_inputs_fail() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for file in ["a.rs", "b.rs"] {
        fs::write(root.join(file), "fn validate() {}\n").unwrap();
    }
    let result = run(root, &["--threshold", "0", "--fix", "--max-fixes", "1"]);
    assert!(result.status.success(), "{result:?}");
    assert!(
        fs::read_to_string(root.join("a.rs"))
            .unwrap()
            .contains("tracing::instrument")
    );
    assert_eq!(
        fs::read_to_string(root.join("b.rs")).unwrap(),
        "fn validate() {}\n"
    );
    fs::write(root.join("broken.rs"), "fn (").unwrap();
    for path in ["missing.rs", "broken.rs"] {
        assert!(!run(root, &["check", path]).status.success());
    }
}
