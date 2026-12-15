use cretspec::{
    agents, files, git,
    manifest::{Guidelines, Lock, Manifest, Source},
    operations, repository, skills, workspace,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

/// Schema version 1 projects always have a code repository.
trait Code {
    fn code(&self) -> PathBuf;
}

impl Code for workspace::ProjectInfo {
    fn code(&self) -> PathBuf {
        self.code.clone().expect("schema version 1 code repository")
    }
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    source: PathBuf,
    code: PathBuf,
    spec: PathBuf,
    guidelines: PathBuf,
    destination: PathBuf,
    manifest: Manifest,
    lock: Lock,
}

fn commit(directory: &Path, message: &str) -> String {
    git::run(directory, ["add", "."]).unwrap();
    git::run(
        directory,
        [
            "-c",
            "user.name=Test Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            message,
        ],
    )
    .unwrap();
    git::run(directory, ["rev-parse", "HEAD"]).unwrap()
}

fn repo(directory: &Path) {
    fs::create_dir_all(directory).unwrap();
    git::run(directory, ["init", "-b", "main"]).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::Builder::new()
            .prefix("cspec-test-")
            .tempdir()
            .unwrap();
        let root = if cfg!(unix) {
            fs::canonicalize(temp.path()).unwrap()
        } else {
            temp.path().to_owned()
        };
        let source = root.join("source repositories");
        let code = source.join("Sample");
        let spec = source.join("Sample-spec");
        let guidelines = source.join("Guides");
        let destination = root.join("destination with spaces");
        repo(&guidelines);
        fs::create_dir_all(guidelines.join("profiles")).unwrap();
        fs::create_dir_all(guidelines.join("guidelines")).unwrap();
        fs::write(guidelines.join("profiles/rust.md"), "# Rust\n").unwrap();
        fs::write(guidelines.join("guidelines/principles.md"), "# Rules\n").unwrap();
        let hash = commit(&guidelines, "Fixture");
        git::run(&guidelines, ["tag", "v0.1.0"]).unwrap();
        repo(&code);
        fs::write(code.join("README.md"), "# Code\n").unwrap();
        commit(&code, "Fixture");
        repo(&spec);
        fs::create_dir(spec.join("spec")).unwrap();
        fs::write(spec.join("spec/vision.md"), "# Spec\n").unwrap();
        let manifest = Manifest {
            schema_version: 1,
            name: "Sample".into(),
            code: Some(Source {
                repository: "../Sample".into(),
            }),
            spec_repository: None,
            repositories: None,
            guidelines: Guidelines {
                repository: "../Guides".into(),
                reference: "v0.1.0".into(),
                mode: None,
            },
            profile: Some("rust".into()),
            agents: cretspec::manifest::default_agents(),
        };
        let lock = Lock {
            schema_version: 1,
            reference: "v0.1.0".into(),
            commit: hash,
        };
        files::write_json(&spec.join("project.json"), &manifest).unwrap();
        files::write_json(&spec.join("guidelines.lock.json"), &lock).unwrap();
        commit(&spec, "Fixture");
        fs::create_dir(&destination).unwrap();
        Self {
            _temp: temp,
            root,
            source,
            code,
            spec,
            guidelines,
            destination,
            manifest,
            lock,
        }
    }
    fn clone(&self) -> workspace::ProjectInfo {
        workspace::clone_project(
            &self.spec.to_string_lossy(),
            None,
            None,
            &self.destination,
            &|_| {},
        )
        .unwrap()
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.binary_cli(Path::new(env!("CARGO_BIN_EXE_cspec")), args)
    }
    fn binary_cli(&self, binary: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(binary);
        command
            .args(args)
            .current_dir(&self.destination)
            .env("CRETSPEC_HOME", self.root.join("personal config"));
        // A concurrent fork can briefly hold the copied executable open for writing
        // on Linux. Only retry if the OS refused to start the process.
        for _ in 0..10 {
            match command.output() {
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                result => return result.unwrap(),
            }
        }
        command.output().unwrap()
    }
}

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn children(path: &Path) -> Vec<String> {
    let mut result = fs::read_dir(path)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    result.sort();
    result
}

fn skill_source(root: &Path, name: &str, instructions: &str) -> PathBuf {
    let directory = root.join(name);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("SKILL.md"), format!("---\nname: {name}\ndescription: >\n  Use when validating a fixture workflow.\n---\n\n{instructions}\n")).unwrap();
    directory
}

#[test]
fn repository_ignore_exceptions_cannot_expose_private_generated_files() {
    let f = Fixture::new();
    let info = f.clone();
    let before = fs::read(info.code().join("AGENTS.md")).unwrap();
    fs::write(info.code().join(".gitignore"), "!AGENTS.md\n").unwrap();
    assert!(agents::check(&info).is_err());
    let error = agents::sync(&info).unwrap_err();
    assert!(format!("{error:#}").contains("expose generated file"));
    assert_eq!(fs::read(info.code().join("AGENTS.md")).unwrap(), before);
    fs::write(info.code().join(".gitignore"), "# Resolved\n").unwrap();
    agents::sync(&info).unwrap();
    agents::check(&info).unwrap();
}

#[test]
fn ignored_snapshot_additions_are_not_exposed_as_adopted_skills() {
    let f = Fixture::new();
    let info = f.clone();
    let exclude = info.active_guidelines.join(".git/info/exclude");
    fs::write(&exclude, "/skills/\n").unwrap();
    skill_source(
        &info.active_guidelines.join("skills"),
        "uncommitted",
        "This is not adopted",
    );
    assert_eq!(
        git::run(&info.active_guidelines, ["status", "--porcelain"]).unwrap(),
        ""
    );
    let error = agents::sync(&info).unwrap_err();
    assert!(format!("{error:#}").contains("outside the locked Git snapshot"));
    assert!(!info.code().join(".agents/skills/uncommitted").exists());
}

#[test]
fn retry_recognizes_a_new_output_written_before_interruption() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new();
    let info = f.clone();
    let source = skill_source(&info.spec.join("spec/skills"), "recover-check", "New skill");
    let bytes = fs::read(source.join("SKILL.md")).unwrap();
    let fingerprint: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut pending: Value = files::read_json(&info.spec.join(".local/agents-state.json")).unwrap();
    pending["files"]["code/.agents/skills/recover-check/SKILL.md"] =
        json!([{"sha256":fingerprint,"executable":false}]);
    files::write_json(&info.spec.join(".local/agents-pending.json"), &pending).unwrap();
    let output = info.code().join(".agents/skills/recover-check/SKILL.md");
    fs::create_dir_all(output.parent().unwrap()).unwrap();
    fs::write(&output, bytes).unwrap();
    agents::sync(&info).unwrap();
    assert!(
        info.spec
            .join(".claude/skills/recover-check/SKILL.md")
            .is_file()
    );
    assert!(!info.spec.join(".local/agents-pending.json").exists());
    agents::check(&info).unwrap();
}

#[test]
fn invalid_proposed_shared_skill_does_not_change_the_definition() {
    let f = Fixture::new();
    let info = f.clone();
    let source = skill_source(
        &info.editable_guidelines.join("skills"),
        "invalid-skill",
        "Draft",
    );
    fs::write(source.join("SKILL.md"), "Invalid frontmatter").unwrap();
    commit(&info.editable_guidelines, "Add malformed skill");
    git::run(&info.editable_guidelines, ["tag", "v0.2.0"]).unwrap();
    let before = fs::read(info.spec.join("project.json")).unwrap();
    assert!(operations::update(&info.spec, "v0.2.0", false, false).is_err());
    assert_eq!(fs::read(info.spec.join("project.json")).unwrap(), before);
    agents::check(&info).unwrap();
    let inventory = skills::inventory(&info).unwrap();
    assert_eq!(inventory.draft_errors.len(), 1);
}

#[cfg(windows)]
#[test]
fn windows_junction_cannot_redirect_generated_resources() {
    let f = Fixture::new();
    let info = f.clone();
    let outside = f.root.join("outside resources");
    fs::create_dir(&outside).unwrap();
    let output = info.code().join(".agents/skills/cspec-workspace");
    fs::rename(&output, info.code().join("preserved-skill")).unwrap();
    let result = git::command("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&output)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(agents::sync(&info).is_err());
    assert!(children(&outside).is_empty());
}

#[test]
fn agent_entry_points_are_discoverable_excluded_and_relocatable() {
    let f = Fixture::new();
    let info = f.clone();
    for base in [
        &info.project_root,
        &info.code(),
        &info.spec,
        &info.editable_guidelines,
    ] {
        for relative in [
            "AGENTS.md",
            ".agents/skills/cspec-workspace/SKILL.md",
            ".claude/skills/cspec-workspace/SKILL.md",
            ".github/instructions/cspec.instructions.md",
            ".cursor/rules/cspec.mdc",
        ] {
            let path = base.join(relative);
            assert!(fs::symlink_metadata(&path).unwrap().is_file());
            if base != &info.project_root {
                git::run(base, ["check-ignore", "--quiet", "--", relative]).unwrap();
            }
        }
        // Claude Code reads AGENTS.md itself; CretSpec generates no CLAUDE.md.
        assert!(!base.join("CLAUDE.md").exists());
        assert!(!base.join("CLAUDE.local.md").exists());
        assert!(
            !fs::read_to_string(base.join("AGENTS.md"))
                .unwrap()
                .contains(&info.project_root.to_string_lossy().to_string())
        );
    }
    let result = agents::sync(&info).unwrap();
    assert_eq!(result.written, 0);
    assert_eq!(result.removed, 0);
    assert!(result.unchanged > 0);
    let moved = f.root.join("new parent with spaces");
    fs::rename(&info.project_root, &moved).unwrap();
    let info = workspace::info(&moved, false, &|_| {}).unwrap();
    agents::check(&info).unwrap();
    for base in [
        &info.project_root,
        &info.code(),
        &info.spec,
        &info.editable_guidelines,
    ] {
        let output = ok(f.cli(&["context", &base.to_string_lossy(), "--json"]));
        let context: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(context["schemaVersion"], 1);
        assert_eq!(context["integration"]["ready"], true);
        assert_eq!(context["project"]["lock"]["commit"], f.lock.commit);
    }
}

#[test]
fn skills_keep_project_sources_and_shared_drafts_separate() {
    let f = Fixture::new();
    let info = f.clone();
    let output = ok(f.cli(&[
        "skill",
        "create",
        "query-validation",
        "--scope",
        "project",
        "--description",
        "Validate query inputs",
        "--location",
        &info.code().to_string_lossy(),
        "--json",
    ]));
    let created: Value = serde_json::from_str(&output).unwrap();
    let source = PathBuf::from(created["source"].as_str().unwrap());
    assert_eq!(
        fs::canonicalize(&source).unwrap(),
        fs::canonicalize(info.spec.join("spec/skills/query-validation")).unwrap()
    );
    fs::create_dir(source.join("references")).unwrap();
    fs::write(
        source.join("references/example.json"),
        b"{\"fixture\":true}",
    )
    .unwrap();
    assert!(agents::check(&info).is_err());
    let synced = ok(f.cli(&["sync", &info.code().to_string_lossy(), "--json"]));
    assert!(
        serde_json::from_str::<Value>(&synced).unwrap()["written"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(
        fs::read(
            info.code()
                .join(".agents/skills/query-validation/references/example.json")
        )
        .unwrap(),
        b"{\"fixture\":true}"
    );
    assert!(
        skills::create(
            &info,
            "query-validation",
            skills::Scope::Project,
            None,
            "Another description"
        )
        .is_err()
    );
    let shared = skills::create(
        &info,
        "release-check",
        skills::Scope::Shared,
        None,
        "Check a release",
    )
    .unwrap();
    assert_eq!(
        shared,
        info.editable_guidelines.join("skills/release-check")
    );
    agents::sync(&info).unwrap();
    assert!(!info.code().join(".agents/skills/release-check").exists());
    let inventory = skills::inventory(&info).unwrap();
    assert!(
        inventory
            .active
            .iter()
            .any(|s| s.name == "query-validation")
    );
    assert!(!inventory.active.iter().any(|s| s.name == "release-check"));
    assert!(
        inventory
            .shared_drafts
            .iter()
            .any(|s| s.name == "release-check")
    );
    commit(&info.editable_guidelines, "Add a shared skill");
    git::run(&info.editable_guidelines, ["tag", "v0.2.0"]).unwrap();
    operations::update(&info.spec, "v0.2.0", false, false).unwrap();
    let updated = workspace::info(&info.spec, false, &|_| {}).unwrap();
    agents::check(&updated).unwrap();
    assert!(
        updated
            .code()
            .join(".agents/skills/release-check/SKILL.md")
            .is_file()
    );
    assert_eq!(updated.lock.as_ref().unwrap().reference, "v0.2.0");
    assert_eq!(info.lock.as_ref().unwrap().reference, "v0.1.0");
}

#[test]
fn synchronization_preflights_conflicts_and_preserves_unrelated_resources() {
    let f = Fixture::new();
    let info = f.clone();
    let source = skill_source(
        &info.spec.join("spec/skills"),
        "check-data",
        "Original instructions",
    );
    agents::sync(&info).unwrap();
    let first = info.project_root.join(".agents/skills/check-data/SKILL.md");
    let before = fs::read(&first).unwrap();
    let edited = info.code().join(".claude/skills/check-data/SKILL.md");
    fs::write(&edited, "User work").unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: check-data\ndescription: Updated check\n---\nNew instructions\n",
    )
    .unwrap();
    assert!(
        agents::sync(&info)
            .unwrap_err()
            .to_string()
            .contains("locally edited")
    );
    assert_eq!(fs::read(&first).unwrap(), before);
    assert_eq!(fs::read(&edited).unwrap(), b"User work");
    fs::remove_file(&edited).unwrap();
    agents::sync(&info).unwrap();
    let keep = info.code().join(".agents/skills/check-data/user-notes.txt");
    fs::write(&keep, "Unmanaged notes").unwrap();
    fs::remove_dir_all(&source).unwrap();
    agents::sync(&info).unwrap();
    assert!(!first.parent().unwrap().exists());
    assert_eq!(fs::read(&keep).unwrap(), b"Unmanaged notes");
    agents::check(&info).unwrap();
}

#[test]
fn sync_prunes_empty_skill_and_resource_directories_across_the_workspace() {
    let f = v2_fixture();
    let info = f.clone();
    role_source(
        &info,
        "app-dev",
        "description: Develop the application.\nrepositories: [app, infra]\n",
        "Check the application.",
    );
    let skills = info.spec.join("spec/skills");
    let source = skill_source(&skills, "check-app", "Check the application.");
    fs::create_dir_all(source.join("references/examples")).unwrap();
    fs::write(source.join("references/examples/case.json"), "{}").unwrap();
    agents::sync(&info).unwrap();

    let mut outputs = Vec::new();
    for base in [
        info.project_root.clone(),
        info.spec.clone(),
        info.editable_guidelines.clone(),
        info.project_root.join("Sample"),
        info.project_root.join("infra"),
        info.project_root.join("roles/app-dev"),
    ] {
        for directory in [".agents/skills", ".claude/skills"] {
            let output = base.join(directory);
            assert!(
                output
                    .join("check-app/references/examples/case.json")
                    .is_file()
            );
            outputs.push(output);
        }
    }

    fs::rename(source, skills.join("validate-app")).unwrap();
    let renamed = skill_source(&skills, "validate-app", "Validate the application.");
    agents::sync(&info).unwrap();
    for output in &outputs {
        assert!(!output.join("check-app").exists(), "{}", output.display());
        assert!(
            output
                .join("validate-app/references/examples/case.json")
                .is_file()
        );
    }

    fs::remove_dir_all(renamed.join("references")).unwrap();
    agents::sync(&info).unwrap();
    for output in &outputs {
        assert!(!output.join("validate-app/references").exists());
        assert!(output.join("validate-app/SKILL.md").is_file());
    }
    agents::check(&info).unwrap();
}

#[test]
fn existing_repository_instructions_are_preserved_and_included() {
    let f = Fixture::new();
    fs::write(
        f.code.join("AGENTS.md"),
        "# Existing\nRun the existing checks.\n",
    )
    .unwrap();
    fs::write(f.code.join("CLAUDE.md"), "# Existing Claude instructions\n").unwrap();
    commit(&f.code, "Add instructions");
    let info = f.clone();
    assert_eq!(
        fs::read_to_string(info.code().join("AGENTS.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "# Existing\nRun the existing checks.\n"
    );
    assert!(
        fs::read_to_string(info.code().join("AGENTS.override.md"))
            .unwrap()
            .contains("Run the existing checks.")
    );
    // A tracked CLAUDE.md stays the repository's choice; doctor explains its effect.
    assert!(!info.code().join("CLAUDE.local.md").exists());
    let warning = operations::diagnose(&info.spec)
        .into_iter()
        .find(|check| check.name == "Claude Code entry points")
        .unwrap();
    assert!(warning.ok);
    assert!(
        warning
            .detail
            .contains(&info.code().join("CLAUDE.md").display().to_string())
    );
    assert_eq!(
        git::run(&info.code(), ["status", "--porcelain"]).unwrap(),
        ""
    );
    fs::write(info.code().join("AGENTS.md"), "Updated tracked guidance\n").unwrap();
    assert!(agents::check(&info).is_err());
    agents::sync(&info).unwrap();
    assert!(
        fs::read_to_string(info.code().join("AGENTS.override.md"))
            .unwrap()
            .contains("Updated tracked guidance")
    );
}

#[test]
fn tracked_generated_files_and_existing_overrides_are_not_replaced() {
    let f = Fixture::new();
    let info = f.clone();
    git::run(&info.code(), ["add", "--force", "AGENTS.md"]).unwrap();
    let before = fs::read(info.code().join("AGENTS.md")).unwrap();
    assert!(
        agents::sync(&info)
            .unwrap_err()
            .to_string()
            .contains("tracked")
    );
    assert_eq!(fs::read(info.code().join("AGENTS.md")).unwrap(), before);
    git::run(&info.code(), ["reset", "--", "AGENTS.md"]).unwrap();
    fs::write(info.code().join("AGENTS.override.md"), "Owner override").unwrap();
    assert!(agents::sync(&info).is_err());
    assert_eq!(
        fs::read(info.code().join("AGENTS.override.md")).unwrap(),
        b"Owner override"
    );
}

#[test]
fn invalid_and_colliding_skills_fail_before_changing_integrations() {
    let f = Fixture::new();
    skill_source(&f.guidelines.join("skills"), "same-name", "Shared skill");
    let hash = commit(&f.guidelines, "Add shared skill");
    git::run(&f.guidelines, ["tag", "v0.2.0"]).unwrap();
    let mut manifest = f.manifest.clone();
    manifest.guidelines.reference = "v0.2.0".into();
    let lock = Lock {
        schema_version: 1,
        reference: "v0.2.0".into(),
        commit: hash,
    };
    files::write_json(&f.spec.join("project.json"), &manifest).unwrap();
    files::write_json(&f.spec.join("guidelines.lock.json"), &lock).unwrap();
    commit(&f.spec, "Adopt shared skill");
    let info = f.clone();
    let output = info.code().join(".agents/skills/same-name/SKILL.md");
    let before = fs::read(&output).unwrap();
    let source = skill_source(
        &info.spec.join("spec/skills"),
        "same-name",
        "Project collision",
    );
    assert!(
        agents::sync(&info)
            .unwrap_err()
            .to_string()
            .contains("both the project source and the active shared source")
    );
    assert_eq!(fs::read(&output).unwrap(), before);
    fs::remove_dir_all(source).unwrap();
    let invalid = skill_source(&info.spec.join("spec/skills"), "invalid", "Original");
    fs::write(
        invalid.join("SKILL.md"),
        "---\nname: wrong-name\ndescription: Example\n---\n",
    )
    .unwrap();
    assert!(agents::sync(&info).is_err());
    assert_eq!(fs::read(&output).unwrap(), before);
    assert!(skills::create(&info, "../outside", skills::Scope::Project, None, "Example").is_err());
    assert!(
        skills::create(
            &info,
            "cspec-workspace",
            skills::Scope::Project,
            None,
            "Example"
        )
        .is_err()
    );
    assert!(skills::create(&info, "con", skills::Scope::Project, None, "Example").is_err());
}

#[test]
fn integration_selection_removes_only_owned_files_and_can_be_disabled() {
    let f = Fixture::new();
    let info = f.clone();
    let mut definition = info.manifest.clone();
    definition.agents = vec![cretspec::manifest::Agent::Copilot];
    files::write_json(&info.spec.join("project.json"), &definition).unwrap();
    let changed = workspace::info(&info.spec, false, &|_| {}).unwrap();
    agents::sync(&changed).unwrap();
    assert!(
        info.code()
            .join(".agents/skills/cspec-workspace/SKILL.md")
            .is_file()
    );
    assert!(children(&info.code().join(".claude/skills")).is_empty());
    assert!(!info.code().join("CLAUDE.md").exists());
    definition.agents.clear();
    files::write_json(&info.spec.join("project.json"), &definition).unwrap();
    let changed = workspace::info(&info.spec, false, &|_| {}).unwrap();
    agents::sync(&changed).unwrap();
    assert!(!info.code().join("AGENTS.md").exists());
    assert!(children(&info.code().join(".agents/skills")).is_empty());
    agents::check(&changed).unwrap();
    let mut old = serde_json::to_value(&f.manifest).unwrap();
    old.as_object_mut().unwrap().remove("agents");
    let old: Manifest = serde_json::from_value(old).unwrap();
    assert_eq!(old.agents, cretspec::manifest::default_agents());
    definition.agents = vec![
        cretspec::manifest::Agent::Codex,
        cretspec::manifest::Agent::Codex,
    ];
    assert!(cretspec::manifest::validate(&definition, Some(&f.lock)).is_err());
}

#[test]
fn pending_sync_is_diagnosed_and_can_be_retried_without_losing_user_work() {
    let f = Fixture::new();
    let info = f.clone();
    let local = info.spec.join(".local");
    let state = fs::read(local.join("agents-state.json")).unwrap();
    fs::write(local.join("agents-pending.json"), &state).unwrap();
    fs::remove_file(info.code().join("AGENTS.md")).unwrap();
    let before = fs::read(local.join("agents-pending.json")).unwrap();
    let report = operations::diagnose(&info.spec);
    assert!(
        report
            .iter()
            .any(|check| !check.ok && check.detail.contains("interrupted"))
    );
    assert_eq!(fs::read(local.join("agents-pending.json")).unwrap(), before);
    assert!(!info.code().join("AGENTS.md").exists());
    agents::sync(&info).unwrap();
    assert!(!local.join("agents-pending.json").exists());
    assert!(info.code().join("AGENTS.md").exists());
    agents::check(&info).unwrap();
    fs::write(local.join("agents-pending.json"), &state).unwrap();
    fs::write(
        info.code().join("AGENTS.md"),
        "User changed this after interruption",
    )
    .unwrap();
    assert!(agents::sync(&info).is_err());
    assert_eq!(
        fs::read(info.code().join("AGENTS.md")).unwrap(),
        b"User changed this after interruption"
    );
}

#[test]
fn sync_removes_claude_entry_points_from_earlier_versions() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new();
    let info = f.clone();
    let state_path = info.spec.join(".local/agents-state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    let mut earlier = Vec::new();
    for (key, path) in [
        ("root/CLAUDE.md", info.project_root.join("CLAUDE.md")),
        ("code/CLAUDE.local.md", info.code().join("CLAUDE.local.md")),
    ] {
        let content = b"@AGENTS.md\n";
        fs::write(&path, content).unwrap();
        let sha256 = Sha256::digest(content)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        state["files"][key] = json!([{ "sha256": sha256, "executable": false }]);
        earlier.push(path);
    }
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    // A user's own CLAUDE.md is never removed; doctor explains that it hides AGENTS.md.
    fs::write(info.spec.join("CLAUDE.md"), "# My notes\n").unwrap();
    assert!(agents::check(&info).is_err());
    let result = agents::sync(&info).unwrap();
    assert_eq!(result.removed, 2);
    for path in earlier {
        assert!(!path.exists(), "{}", path.display());
    }
    assert_eq!(
        fs::read_to_string(info.spec.join("CLAUDE.md")).unwrap(),
        "# My notes\n"
    );
    agents::check(&info).unwrap();
    let warnings = agents::claude_warnings(&info);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(&info.spec.join("CLAUDE.md").display().to_string()));
}

#[test]
fn simultaneous_sync_and_malicious_ownership_paths_are_rejected() {
    let f = Fixture::new();
    let info = f.clone();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(info.spec.join(".local/agents.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    assert!(
        agents::sync(&info)
            .unwrap_err()
            .to_string()
            .contains("Another")
    );
    lock.unlock().unwrap();
    drop(lock);
    agents::sync(&info).unwrap();
    let state_path = info.spec.join(".local/agents-state.json");
    let mut state: Value = files::read_json(&state_path).unwrap();
    state["files"]["code/../../outside"] = state["files"]["code/AGENTS.md"].clone();
    files::write_json(&state_path, &state).unwrap();
    assert!(agents::sync(&info).is_err());
    assert!(!f.root.join("outside").exists());
}

#[test]
fn adopted_definition_is_reported_when_agent_refresh_conflicts() {
    let f = Fixture::new();
    let info = f.clone();
    fs::write(
        info.editable_guidelines.join("profiles/rust.md"),
        "# Updated Rust\n",
    )
    .unwrap();
    commit(&info.editable_guidelines, "Update guidance");
    git::run(&info.editable_guidelines, ["tag", "v0.2.0"]).unwrap();
    fs::write(info.code().join("AGENTS.md"), "Local user edit").unwrap();
    let error = operations::update(&info.spec, "v0.2.0", false, false).unwrap_err();
    assert!(error.to_string().contains("definition is saved"));
    let (manifest, _) = cretspec::manifest::read(&info.spec).unwrap();
    assert_eq!(manifest.guidelines.reference, "v0.2.0");
    assert_eq!(
        fs::read(info.code().join("AGENTS.md")).unwrap(),
        b"Local user edit"
    );
    fs::remove_file(info.code().join("AGENTS.md")).unwrap();
    let updated = workspace::info(&info.spec, false, &|_| {}).unwrap();
    agents::sync(&updated).unwrap();
    agents::check(&updated).unwrap();
}

#[cfg(unix)]
#[test]
fn linked_sources_and_targets_are_rejected_and_executable_resources_survive() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let info = f.clone();
    let source = skill_source(
        &info.spec.join("spec/skills"),
        "run-check",
        "Use scripts/check.sh when asked",
    );
    fs::create_dir(source.join("scripts")).unwrap();
    let script = source.join("scripts/check.sh");
    fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    agents::sync(&info).unwrap();
    let destination = info
        .code()
        .join(".agents/skills/run-check/scripts/check.sh");
    assert_ne!(
        fs::metadata(destination).unwrap().permissions().mode() & 0o111,
        0
    );
    symlink(f.root.join("outside"), source.join("escape")).unwrap();
    assert!(agents::sync(&info).is_err());
    fs::remove_file(source.join("escape")).unwrap();
    let generated = info.code().join("AGENTS.md");
    fs::remove_file(&generated).unwrap();
    symlink(f.root.join("outside"), &generated).unwrap();
    assert!(agents::sync(&info).is_err());
    assert!(!f.root.join("outside").exists());
}

#[test]
fn references_work_across_transports_and_reject_credentials() {
    assert_eq!(
        repository::resolve("../Code", "https://github.com/owner/Code-spec.git").unwrap(),
        "https://github.com/owner/Code"
    );
    assert_eq!(
        repository::resolve(
            "../Guides.git",
            "ssh://git@example.test:2222/group/Code-spec.git"
        )
        .unwrap(),
        "ssh://git@example.test:2222/group/Guides.git"
    );
    assert_eq!(
        repository::resolve("../Code", "git@example.test:group/Code-spec.git").unwrap(),
        "git@example.test:group/Code"
    );
    let source = files::absolute("source with spaces/Code-spec").unwrap();
    assert_eq!(
        repository::resolve("../Code", &source.to_string_lossy()).unwrap(),
        source.parent().unwrap().join("Code").to_string_lossy()
    );
    assert!(repository::validate("ext::untrusted command").is_err());
    assert!(repository::validate("https://token@example.test/repo").is_err());
    assert!(repository::resolve(&source.to_string_lossy(), "https://example.test/spec").is_err());
    assert_eq!(
        repository::identity("git@github.com:owner/repo.git").unwrap(),
        repository::identity("https://github.com/owner/repo").unwrap()
    );
}

#[test]
fn short_names_and_explicit_paths_have_distinct_meaning() {
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(
        repository::namespace("owner", &cwd).unwrap(),
        "git@github.com:owner"
    );
    assert_eq!(
        repository::spec_source("Sample-spec", Some("owner"), &cwd).unwrap(),
        "git@github.com:owner/Sample-spec"
    );
    assert_eq!(
        repository::spec_source("./Sample-spec", Some("owner"), &cwd).unwrap(),
        cwd.join("Sample-spec").to_string_lossy()
    );
    assert!(repository::spec_source("Sample-spec", None, &cwd).is_err());
    for name in ["CON", "Lpt9.txt", "trailing.", "../outside", ""] {
        assert!(!files::portable_name(name));
    }
}

#[test]
fn clone_creates_three_repositories_local_integrations_and_an_exact_snapshot() {
    let f = Fixture::new();
    fs::write(f.guidelines.join("draft.md"), "Uncommitted work").unwrap();
    let info = f.clone();
    assert_eq!(children(&f.destination), ["Sample"]);
    assert_eq!(
        children(&info.project_root)
            .into_iter()
            .filter(|name| info.project_root.join(name).join(".git").is_dir())
            .collect::<Vec<_>>(),
        ["Guides", "Sample", "Sample-spec"]
    );
    assert_eq!(
        git::run(&info.active_guidelines, ["rev-parse", "HEAD"]).unwrap(),
        f.lock.commit
    );
    assert_eq!(
        git::run(&info.editable_guidelines, ["branch", "--show-current"]).unwrap(),
        "main"
    );
    assert!(!info.active_guidelines.join("draft.md").exists());
    assert!(!info.spec.join(".local/project.code-workspace").exists());
    for repo in [&info.spec, &info.code()] {
        assert_eq!(git::run(repo, ["status", "--porcelain"]).unwrap(), "");
    }
    assert!(f.guidelines.join("draft.md").exists());
}

#[test]
fn editor_regeneration_preserves_settings_and_follows_the_spec() {
    let f = Fixture::new();
    let info = f.clone();
    let file = workspace::editor_workspace(&info.spec.join("spec")).unwrap();
    let mut editor: Value = files::read_json(&file).unwrap();
    editor["settings"] = json!({"editor.tabSize":2});
    files::write_json(&file, &editor).unwrap();
    fs::rename(info.code(), info.project_root.join("RenamedSample")).unwrap();
    let mut manifest = f.manifest.clone();
    manifest.name = "RenamedSample".into();
    files::write_json(&info.spec.join("project.json"), &manifest).unwrap();
    workspace::editor_workspace(&info.spec).unwrap();
    let editor: Value = files::read_json(&file).unwrap();
    assert_eq!(editor["settings"]["editor.tabSize"], 2);
    assert_eq!(editor["folders"][0]["path"], "../../RenamedSample");
    fs::remove_file(&file).unwrap();
    assert_eq!(
        fs::canonicalize(workspace::editor_workspace(&info.spec).unwrap()).unwrap(),
        fs::canonicalize(file).unwrap()
    );
}

#[test]
fn project_can_move_without_a_registry_or_original_guidelines_source() {
    let f = Fixture::new();
    let info = f.clone();
    let moved = f.root.join("relocated project");
    fs::rename(&info.project_root, &moved).unwrap();
    fs::rename(
        &f.guidelines,
        f.root.join("unavailable original guidelines"),
    )
    .unwrap();
    let current = workspace::info(&moved, true, &|_| {}).unwrap();
    assert_eq!(current.code(), moved.join("Sample"));
    for start in [
        &moved,
        &current.code(),
        &current.spec,
        &current.editable_guidelines,
    ] {
        assert_eq!(
            fs::canonicalize(workspace::find_spec(start).unwrap()).unwrap(),
            fs::canonicalize(&current.spec).unwrap()
        );
    }
}

#[test]
fn destinations_and_enclosing_repositories_are_preserved() {
    let f = Fixture::new();
    let target = f.destination.join("existing");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep.txt"), "Keep me").unwrap();
    assert!(
        workspace::clone_project(
            &f.spec.to_string_lossy(),
            Some(&target),
            None,
            &f.destination,
            &|_| {}
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(target.join("keep.txt")).unwrap(),
        "Keep me"
    );
    assert!(
        workspace::clone_project(
            &f.spec.to_string_lossy(),
            Some(&f.code.join("private-spec")),
            None,
            &f.destination,
            &|_| {}
        )
        .is_err()
    );
}

#[test]
fn attaching_preserves_uncommitted_code_and_rejects_wrong_placement() {
    let f = Fixture::new();
    let spec = f.destination.join("Sample-spec");
    let code = f.destination.join("Sample");
    git::clone(&f.spec.to_string_lossy(), &spec).unwrap();
    git::clone(&f.code.to_string_lossy(), &code).unwrap();
    fs::write(code.join("README.md"), "User draft").unwrap();
    workspace::attach(Some(&code), &spec, false, &|_| {}).unwrap();
    assert_eq!(
        fs::read_to_string(code.join("README.md")).unwrap(),
        "User draft"
    );
    assert!(workspace::attach(Some(&f.code), &spec, false, &|_| {}).is_err());
}

#[test]
fn changed_cache_and_moved_tag_cannot_substitute_guidelines() {
    let f = Fixture::new();
    let info = f.clone();
    fs::write(
        info.active_guidelines.join("guidelines/principles.md"),
        "Changed cache",
    )
    .unwrap();
    assert!(workspace::info(&info.spec, true, &|_| {}).is_err());
    fs::write(f.guidelines.join("new.md"), "New guidance").unwrap();
    commit(&f.guidelines, "Changed rules");
    git::run(&f.guidelines, ["tag", "-f", "v0.1.0"]).unwrap();
    assert!(
        workspace::clone_project(
            &f.spec.to_string_lossy(),
            Some(&f.root.join("retry")),
            None,
            &f.destination,
            &|_| {}
        )
        .is_err()
    );
}

#[test]
fn unknown_manifest_fields_fail_before_code_is_cloned() {
    let f = Fixture::new();
    let mut manifest = serde_json::to_value(&f.manifest).unwrap();
    manifest["run"] = json!("untrusted command");
    files::write_json(&f.spec.join("project.json"), &manifest).unwrap();
    commit(&f.spec, "Invalid fixture");
    assert!(
        workspace::clone_project(
            &f.spec.to_string_lossy(),
            None,
            None,
            &f.destination,
            &|_| {}
        )
        .is_err()
    );
    assert!(!f.destination.join("Sample").exists());
}

#[test]
fn help_and_version_need_no_configuration() {
    let f = Fixture::new();
    assert!(ok(f.cli(&["--help"])).contains("Usage:"));
    assert_eq!(
        ok(f.cli(&["--version"])),
        format!("cspec {}", env!("CARGO_PKG_VERSION"))
    );
    let output = f.cli(&["project", "clone", "Sample-spec"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Configure a repository namespace"));
    assert!(
        !f.cli(&["project", "open", "--unsupported"])
            .status
            .success()
    );
}

#[test]
fn standalone_executable_clones_and_discovers_without_a_source_checkout() {
    let f = Fixture::new();
    let binary = f.root.join(if cfg!(windows) {
        "installed-cspec.exe"
    } else {
        "installed-cspec"
    });
    fs::copy(env!("CARGO_BIN_EXE_cspec"), &binary).unwrap();
    ok(f.binary_cli(
        &binary,
        &["config", "namespace", &f.source.to_string_lossy()],
    ));
    ok(f.binary_cli(&binary, &["project", "clone", "Sample-spec"]));
    fs::remove_file(f.root.join("personal config/config.json")).unwrap();
    let root = f.destination.join("Sample");
    let output = ok(f.binary_cli(&binary, &["project", "info", &root.to_string_lossy()]));
    let info: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        Path::new(info["code"].as_str().unwrap()),
        root.join("Sample")
    );
    assert_eq!(
        ok(f.binary_cli(
            &binary,
            &["guidelines", "edit", &root.to_string_lossy(), "--print"]
        )),
        root.join("Guides").to_string_lossy()
    );
}

#[test]
fn namespace_migration_preserves_preferences_even_when_the_old_clone_moved() {
    let f = Fixture::new();
    ok(f.cli(&["config", "namespace", "owner"]));
    let file = f.root.join("personal config/config.json");
    let before = fs::read(&file).unwrap();
    assert!(
        !f.cli(&["config", "namespace", "https://token@example.test/owner"])
            .status
            .success()
    );
    assert_eq!(fs::read(&file).unwrap(), before);
    files::write_json(
        &file,
        &json!({"schemaVersion":1,"guidelinesRoot":f.guidelines,"preference":"keep"}),
    )
    .unwrap();
    assert_eq!(
        ok(f.cli(&["config", "namespace"])),
        f.source.to_string_lossy()
    );
    fs::rename(&f.guidelines, f.root.join("moved guidelines")).unwrap();
    ok(f.cli(&["config", "namespace", "owner"]));
    let value: Value = files::read_json(&file).unwrap();
    assert_eq!(
        value,
        json!({"schemaVersion":2,"repositoryNamespace":"git@github.com:owner","preference":"keep"})
    );
}

#[test]
fn tracked_local_files_and_unrelated_guidelines_are_rejected() {
    let f = Fixture::new();
    let info = f.clone();
    git::run(
        &info.editable_guidelines,
        [
            "remote",
            "set-url",
            "origin",
            "https://example.test/unrelated",
        ],
    )
    .unwrap();
    assert!(workspace::info(&info.spec, true, &|_| {}).is_err());
    fs::create_dir(f.spec.join(".local")).unwrap();
    fs::write(f.spec.join(".local/keep.txt"), "Tracked file").unwrap();
    commit(&f.spec, "Tracked local file");
    assert!(workspace::attach(Some(&f.code), &f.spec, false, &|_| {}).is_err());
    assert_eq!(
        fs::read_to_string(f.spec.join(".local/keep.txt")).unwrap(),
        "Tracked file"
    );
}

#[test]
fn unrelated_code_at_the_expected_path_is_not_changed() {
    let f = Fixture::new();
    let spec = f.destination.join("Sample-spec");
    let code = f.destination.join("Sample");
    git::clone(&f.spec.to_string_lossy(), &spec).unwrap();
    repo(&code);
    fs::write(code.join("README.md"), "Independent product").unwrap();
    let head = commit(&code, "Independent");
    assert!(workspace::info(&spec, true, &|_| {}).is_err());
    assert_eq!(git::run(&code, ["rev-parse", "HEAD"]).unwrap(), head);
    assert!(!spec.join(".local").exists());
}

#[test]
fn editing_one_project_does_not_change_another_or_either_snapshot() {
    let f = Fixture::new();
    let first = f.clone();
    let second = workspace::clone_project(
        &f.spec.to_string_lossy(),
        Some(&f.root.join("Second")),
        None,
        &f.destination,
        &|_| {},
    )
    .unwrap();
    fs::write(
        first.editable_guidelines.join("guidelines/principles.md"),
        "Local proposal",
    )
    .unwrap();
    for directory in [
        &second.editable_guidelines,
        &first.active_guidelines,
        &second.active_guidelines,
    ] {
        assert_eq!(
            fs::read_to_string(directory.join("guidelines/principles.md"))
                .unwrap()
                .trim(),
            "# Rules"
        );
    }
    workspace::info(&first.code(), true, &|_| {}).unwrap();
}

#[test]
fn ambiguous_discovery_requires_an_explicit_spec() {
    let f = Fixture::new();
    let info = f.clone();
    git::clone(
        &f.spec.to_string_lossy(),
        &info.project_root.join("Another-spec"),
    )
    .unwrap();
    assert!(workspace::find_spec(&info.project_root).is_err());
    assert_eq!(workspace::find_spec(&info.spec).unwrap(), info.spec);
}

#[test]
fn inspection_without_preparation_does_not_create_local_context() {
    let f = Fixture::new();
    assert!(workspace::info(&f.spec, false, &|_| {}).is_err());
    assert!(!f.spec.join(".local").exists());
}

#[test]
fn malformed_editor_settings_are_preserved_on_failure() {
    let f = Fixture::new();
    let info = f.clone();
    let file = info.spec.join(".local/project.code-workspace");
    fs::write(&file, "[1,2,3]\n").unwrap();
    assert!(workspace::editor_workspace(&info.spec).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "[1,2,3]\n");
}

#[test]
fn initialize_from_pinned_templates_preserves_existing_files_and_can_be_cloned() {
    let f = Fixture::new();
    let templates = f.guidelines.join("templates/spec/spec");
    fs::create_dir_all(&templates).unwrap();
    for name in [
        "vision",
        "scope",
        "requirements",
        "architecture",
        "decisions",
        "roadmap",
        "acceptance",
        "project-rules",
    ] {
        fs::write(templates.join(format!("{name}.md")), format!("# {name}\n")).unwrap();
    }
    let hash = commit(&f.guidelines, "Add templates");
    git::run(&f.guidelines, ["tag", "v0.2.0"]).unwrap();
    let spec = f.source.join("Fresh-spec");
    repo(&spec);
    fs::write(spec.join("README.md"), "Existing readme").unwrap();
    operations::initialize(operations::InitOptions {
        directory: &spec,
        name: "Fresh",
        code: Some("../Sample"),
        guidelines: "../Guides",
        reference: Some("v0.2.0"),
        pinned: true,
        profile: Some("rust"),
        repositories: &[],
        existing_spec: false,
    })
    .unwrap();
    assert_eq!(
        fs::read_to_string(spec.join("README.md")).unwrap(),
        "Existing readme"
    );
    let lock: Lock = files::read_json(&spec.join("guidelines.lock.json")).unwrap();
    assert_eq!(lock.commit, hash);
    assert_eq!(children(&spec.join("spec")).len(), 8);
    assert!(
        operations::initialize(operations::InitOptions {
            directory: &spec,
            name: "Fresh",
            code: Some("../Sample"),
            guidelines: "../Guides",
            reference: Some("v0.2.0"),
            pinned: true,
            profile: Some("rust"),
            repositories: &[],
            existing_spec: false,
        })
        .is_err()
    );
    commit(&spec, "Define project");
    let info =
        workspace::clone_project(&spec.to_string_lossy(), None, None, &f.destination, &|_| {})
            .unwrap();
    assert_eq!(info.manifest.name, "Fresh");
    assert_eq!(info.lock.as_ref().unwrap().commit, hash);
}

#[test]
fn initialization_validates_all_templates_before_writing() {
    let f = Fixture::new();
    let spec = f.source.join("Fresh-spec");
    repo(&spec);
    assert!(
        operations::initialize(operations::InitOptions {
            directory: &spec,
            name: "Fresh",
            code: Some("../Sample"),
            guidelines: "../Guides",
            reference: Some("v0.1.0"),
            pinned: true,
            profile: Some("rust"),
            repositories: &[],
            existing_spec: false,
        })
        .is_err()
    );
    assert!(!spec.join("project.json").exists());
    assert!(!spec.join("spec").exists());
}

#[test]
fn guideline_preview_and_adoption_preserve_drafts_and_other_projects() {
    let f = Fixture::new();
    let info = f.clone();
    let manifest_before = fs::read(info.spec.join("project.json")).unwrap();
    let lock_before = fs::read(info.spec.join("guidelines.lock.json")).unwrap();
    fs::write(
        info.editable_guidelines.join("draft.md"),
        "Work in progress",
    )
    .unwrap();
    let head_before = git::run(&info.editable_guidelines, ["rev-parse", "HEAD"]).unwrap();
    fs::write(
        f.guidelines.join("guidelines/principles.md"),
        "# Updated rules\n",
    )
    .unwrap();
    let next = commit(&f.guidelines, "Update rules");
    git::run(&f.guidelines, ["tag", "v0.2.0"]).unwrap();
    let preview = operations::update(&info.code(), "v0.2.0", true, true).unwrap();
    assert!(!preview.applied);
    assert_eq!(preview.selected.commit, next);
    assert_eq!(
        fs::read(info.spec.join("project.json")).unwrap(),
        manifest_before
    );
    assert_eq!(
        fs::read(info.spec.join("guidelines.lock.json")).unwrap(),
        lock_before
    );
    assert!(operations::update(&info.spec, "missing", false, false).is_err());
    let applied = operations::update(&info.spec, "v0.2.0", false, false).unwrap();
    assert!(applied.applied);
    let updated = workspace::info(&info.spec, false, &|_| {}).unwrap();
    assert_eq!(updated.lock.as_ref().unwrap().commit, next);
    assert_eq!(updated.manifest.guidelines.reference, "v0.2.0");
    assert_eq!(
        git::run(&info.editable_guidelines, ["rev-parse", "HEAD"]).unwrap(),
        head_before
    );
    assert_eq!(
        fs::read_to_string(info.editable_guidelines.join("draft.md")).unwrap(),
        "Work in progress"
    );
    let original: Lock = files::read_json(&f.spec.join("guidelines.lock.json")).unwrap();
    assert_eq!(original.commit, f.lock.commit);
    assert!(!info.spec.join(".local/definition-update.json").exists());
}

#[test]
fn interrupted_adoption_can_be_recovered_without_overwriting_unrelated_edits() {
    let f = Fixture::new();
    let info = f.clone();
    let old_manifest = fs::read_to_string(info.spec.join("project.json")).unwrap();
    let old_lock = fs::read_to_string(info.spec.join("guidelines.lock.json")).unwrap();
    let mut new_manifest = info.manifest.clone();
    new_manifest.guidelines.reference = "v0.2.0".into();
    let mut new_lock = info.lock.clone().unwrap();
    new_lock.reference = "v0.2.0".into();
    let journal = info.spec.join(".local/definition-update.json");
    files::write_json(
        &journal,
        &json!({"oldManifest": old_manifest, "oldLock": old_lock,
        "newManifest": new_manifest, "newLock": new_lock}),
    )
    .unwrap();
    files::write_json(&info.spec.join("project.json"), &new_manifest).unwrap();
    assert!(workspace::info(&info.code(), true, &|_| {}).is_err());
    new_manifest.name = "UserEdit".into();
    files::write_json(&info.spec.join("project.json"), &new_manifest).unwrap();
    assert!(operations::recover(&info.code()).is_err());
    assert!(journal.exists());
    new_manifest.name = info.manifest.name.clone();
    files::write_json(&info.spec.join("project.json"), &new_manifest).unwrap();
    operations::recover(&info.code()).unwrap();
    assert_eq!(
        fs::read_to_string(info.spec.join("project.json")).unwrap(),
        old_manifest
    );
    assert_eq!(
        fs::read_to_string(info.spec.join("guidelines.lock.json")).unwrap(),
        old_lock
    );
    assert!(!journal.exists());
}

#[test]
fn doctor_reports_failure_without_creating_context_and_success_after_clone() {
    let f = Fixture::new();
    let output = f.cli(&["project", "doctor", &f.spec.to_string_lossy(), "--json"]);
    assert!(!output.status.success());
    let checks: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert!(checks.iter().any(|c| c["ok"] == false));
    assert!(!f.spec.join(".local").exists());
    let info = f.clone();
    let checks: Vec<Value> = serde_json::from_str(&ok(f.cli(&[
        "project",
        "doctor",
        &info.code().to_string_lossy(),
        "--json",
    ])))
    .unwrap();
    assert!(checks.iter().all(|c| c["ok"] == true));
    assert!(f.cli(&[]).status.success());
}

fn working_fixture() -> Fixture {
    let mut f = Fixture::new();
    f.manifest.guidelines.reference = "main".into();
    // A legacy manifest without a lock defaults to the working tree too.
    files::write_json(&f.spec.join("project.json"), &f.manifest).unwrap();
    fs::remove_file(f.spec.join("guidelines.lock.json")).unwrap();
    commit(&f.spec, "Use editable guidelines");
    f
}

#[test]
fn working_tree_clone_reads_local_rules_and_uncommitted_shared_skills() {
    let f = working_fixture();
    let info = f.clone();
    assert!(info.lock.is_none());
    assert_eq!(info.active_guidelines, info.editable_guidelines);
    assert!(!info.spec.join(".local/guidelines").exists());
    assert!(!info.spec.join("guidelines.lock.json").exists());
    assert_eq!(info.guidelines.branch.as_deref(), Some("main"));
    let rules = info.editable_guidelines.join("guidelines/principles.md");
    fs::write(&rules, "# Locally edited rules\n").unwrap();
    assert!(agents::instruction_sources(&info).contains(&rules));
    let output: Value = serde_json::from_str(&ok(f.cli(&[
        "skill",
        "create",
        "shared-check",
        "--scope",
        "shared",
        "--description",
        "Check a reusable workflow",
        "--location",
        &info.code().to_string_lossy(),
        "--json",
    ])))
    .unwrap();
    assert!(output["nextStep"].as_str().unwrap().contains("cspec sync"));
    let source = info
        .editable_guidelines
        .join("skills/shared-check/SKILL.md");
    let refreshed = workspace::info(&info.code(), false, &|_| {}).unwrap();
    assert!(refreshed.guidelines.dirty);
    let inventory = skills::inventory(&refreshed).unwrap();
    assert!(inventory.shared_drafts.is_empty());
    assert!(inventory.active.iter().any(|s| s.name == "shared-check"));
    assert!(agents::check(&refreshed).is_err());
    ok(f.cli(&["sync", &info.code().to_string_lossy()]));
    assert_eq!(
        fs::read(&source).unwrap(),
        fs::read(info.code().join(".agents/skills/shared-check/SKILL.md")).unwrap()
    );
    let bootstrap = fs::read_to_string(info.code().join("AGENTS.md")).unwrap();
    assert!(bootstrap.contains("Local guideline edits are active immediately"));
    assert!(!bootstrap.contains("Shared drafts require"));
    let context: Value = serde_json::from_str(&ok(f.cli(&[
        "context",
        &info.code().to_string_lossy(),
        "--json",
    ])))
    .unwrap();
    assert_eq!(context["project"]["lock"], Value::Null);
    assert_eq!(context["project"]["guidelines"]["mode"], "workingTree");
    assert_eq!(context["project"]["guidelines"]["dirty"], true);
    assert_eq!(context["integration"]["ready"], true);
    let checks = operations::diagnose(&info.code());
    assert!(checks.iter().all(|c| c.ok));
    assert!(
        checks
            .iter()
            .any(|c| c.detail.contains("local changes are active"))
    );
}

#[test]
fn working_tree_commands_never_fetch_pull_or_switch_and_manual_git_updates_skills() {
    let f = working_fixture();
    let info = f.clone();
    let before = info.guidelines.commit.clone();
    skill_source(
        &f.guidelines.join("skills"),
        "remote-check",
        "Published shared workflow",
    );
    let remote = commit(&f.guidelines, "Publish shared skill");
    git::run(&info.editable_guidelines, ["switch", "-c", "local-work"]).unwrap();
    fs::write(info.editable_guidelines.join("draft.md"), "Local draft").unwrap();
    for args in [
        vec!["project", "info"],
        vec!["project", "open"],
        vec!["context"],
        vec!["sync"],
        vec!["project", "doctor"],
    ] {
        let code = info.code();
        let path = code.to_string_lossy();
        let mut args = args;
        args.push(&path);
        if args[1] == "open" {
            args.push("--print");
        }
        ok(f.cli(&args));
    }
    assert_eq!(
        git::run(&info.editable_guidelines, ["rev-parse", "origin/main"]).unwrap(),
        before
    );
    assert_eq!(
        git::run(&info.editable_guidelines, ["rev-parse", "HEAD"]).unwrap(),
        before
    );
    assert_eq!(
        git::run(&info.editable_guidelines, ["branch", "--show-current"]).unwrap(),
        "local-work"
    );
    assert_eq!(
        fs::read_to_string(info.editable_guidelines.join("draft.md")).unwrap(),
        "Local draft"
    );
    assert!(!info.code().join(".agents/skills/remote-check").exists());
    assert!(
        operations::diagnose(&info.code())
            .iter()
            .any(|c| c.detail.contains("differs from configured"))
    );
    git::run(&info.editable_guidelines, ["switch", "main"]).unwrap();
    git::run(&info.editable_guidelines, ["fetch", "origin"]).unwrap();
    let fetched = workspace::info(&info.code(), false, &|_| {}).unwrap();
    assert_eq!(fetched.guidelines.behind, Some(1));
    assert_eq!(fetched.guidelines.commit, before);
    git::run(&info.editable_guidelines, ["pull", "--ff-only"]).unwrap();
    ok(f.cli(&["sync", &info.code().to_string_lossy()]));
    assert!(
        info.code()
            .join(".agents/skills/remote-check/SKILL.md")
            .is_file()
    );
    git::run(&info.editable_guidelines, ["checkout", "--detach", &remote]).unwrap();
    let detached = workspace::info(&info.code(), true, &|_| {}).unwrap();
    assert!(detached.guidelines.branch.is_none());
    assert!(
        operations::diagnose(&info.code())
            .iter()
            .any(|c| c.detail.contains("detached HEAD"))
    );
    assert!(operations::unlock(&info.code(), false).is_err());
    assert!(detached.lock.is_none());
}

#[test]
fn new_initialization_uses_remote_default_branch_without_a_lock() {
    let f = Fixture::new();
    let templates = f.guidelines.join("templates/spec/spec");
    fs::create_dir_all(&templates).unwrap();
    for name in [
        "vision",
        "scope",
        "requirements",
        "architecture",
        "decisions",
        "roadmap",
        "acceptance",
        "project-rules",
    ] {
        fs::write(templates.join(format!("{name}.md")), format!("# {name}\n")).unwrap();
    }
    commit(&f.guidelines, "Add templates");
    git::run(&f.guidelines, ["branch", "-m", "trunk"]).unwrap();
    let spec = f.source.join("Fresh-spec");
    repo(&spec);
    ok(f.cli(&[
        "project",
        "init",
        &spec.to_string_lossy(),
        "--name",
        "Fresh",
        "--code",
        "../Sample",
        "--guidelines",
        "../Guides",
        "--profile",
        "rust",
    ]));
    let (manifest, lock) = cretspec::manifest::read(&spec).unwrap();
    assert!(lock.is_none());
    assert_eq!(manifest.guidelines.reference, "trunk");
    assert_eq!(
        manifest.guidelines.mode,
        Some(cretspec::manifest::GuidelinesMode::WorkingTree)
    );
    commit(&spec, "Define project");
    let info =
        workspace::clone_project(&spec.to_string_lossy(), None, None, &f.destination, &|_| {})
            .unwrap();
    assert_eq!(info.guidelines.branch.as_deref(), Some("trunk"));
    assert_eq!(info.active_guidelines, info.editable_guidelines);
    let other = f.source.join("Other-spec");
    repo(&other);
    let failure = f.cli(&[
        "project",
        "init",
        &other.to_string_lossy(),
        "--name",
        "Other",
        "--code",
        "../Sample",
        "--guidelines",
        "../Guides",
        "--profile",
        "rust",
        "--lock",
    ]);
    assert!(!failure.status.success());
    assert!(!other.join("project.json").exists());
}

#[test]
fn working_tree_clone_selects_configured_branch_and_rejects_tags() {
    let mut f = working_fixture();
    git::run(&f.guidelines, ["switch", "-c", "development"]).unwrap();
    fs::write(f.guidelines.join("profiles/rust.md"), "# Development rules").unwrap();
    commit(&f.guidelines, "Change branch rules");
    git::run(&f.guidelines, ["switch", "main"]).unwrap();
    f.manifest.guidelines.reference = "development".into();
    files::write_json(&f.spec.join("project.json"), &f.manifest).unwrap();
    commit(&f.spec, "Select guidelines branch");
    let info = f.clone();
    assert_eq!(info.guidelines.branch.as_deref(), Some("development"));
    assert_eq!(
        fs::read_to_string(info.active_guidelines.join("profiles/rust.md")).unwrap(),
        "# Development rules"
    );
    let mut invalid = info.manifest.clone();
    invalid.guidelines.reference = "v0.1.0".into();
    files::write_json(&info.spec.join("project.json"), &invalid).unwrap();
    assert!(workspace::info(&info.code(), true, &|_| {}).is_err());
    assert_eq!(
        git::run(&info.editable_guidelines, ["branch", "--show-current"]).unwrap(),
        "development"
    );
}

#[test]
fn optional_pinning_and_unlock_preserve_drafts_snapshots_and_preview_definition() {
    let f = working_fixture();
    let info = f.clone();
    skill_source(
        &info.editable_guidelines.join("skills"),
        "local-check",
        "Uncommitted shared skill",
    );
    agents::sync(&info).unwrap();
    let original = fs::read(info.spec.join("project.json")).unwrap();
    operations::update(&info.code(), "v0.1.0", true, false).unwrap();
    assert_eq!(fs::read(info.spec.join("project.json")).unwrap(), original);
    assert!(!info.spec.join("guidelines.lock.json").exists());
    operations::update(&info.code(), "v0.1.0", false, false).unwrap();
    let pinned = workspace::info(&info.code(), false, &|_| {}).unwrap();
    assert_eq!(pinned.lock.as_ref().unwrap().commit, f.lock.commit);
    assert!(
        !pinned
            .code()
            .join(".agents/skills/local-check/SKILL.md")
            .exists()
    );
    assert!(
        pinned
            .editable_guidelines
            .join("skills/local-check/SKILL.md")
            .exists()
    );
    let definition = fs::read(pinned.spec.join("project.json")).unwrap();
    let lock = fs::read(pinned.spec.join("guidelines.lock.json")).unwrap();
    ok(f.cli(&[
        "guidelines",
        "unlock",
        &info.code().to_string_lossy(),
        "--preview",
    ]));
    assert_eq!(
        fs::read(pinned.spec.join("project.json")).unwrap(),
        definition
    );
    assert_eq!(
        fs::read(pinned.spec.join("guidelines.lock.json")).unwrap(),
        lock
    );
    // An explicit pin cannot silently downgrade when its lock is lost.
    fs::remove_file(pinned.spec.join("guidelines.lock.json")).unwrap();
    assert!(workspace::info(&pinned.code(), false, &|_| {}).is_err());
    fs::write(pinned.spec.join("guidelines.lock.json"), lock).unwrap();
    ok(f.cli(&["guidelines", "unlock", &info.code().to_string_lossy()]));
    let unlocked = workspace::info(&info.code(), false, &|_| {}).unwrap();
    assert!(unlocked.lock.is_none());
    assert!(unlocked.guidelines.dirty);
    assert_eq!(
        fs::canonicalize(&unlocked.active_guidelines).unwrap(),
        fs::canonicalize(&info.editable_guidelines).unwrap()
    );
    assert!(pinned.active_guidelines.is_dir());
    assert!(
        info.code()
            .join(".agents/skills/local-check/SKILL.md")
            .exists()
    );
    assert!(!info.spec.join(".local/definition-update.json").exists());
}

#[test]
fn interrupted_pin_and_unlock_restore_lock_presence_and_exact_original_text() {
    let f = working_fixture();
    let info = f.clone();
    for unlocking in [false, true] {
        if unlocking {
            operations::update(&info.code(), "v0.1.0", false, false).unwrap();
        }
        let current = workspace::info(&info.code(), false, &|_| {}).unwrap();
        let old_manifest = fs::read_to_string(current.spec.join("project.json")).unwrap();
        let old_lock = fs::read_to_string(current.spec.join("guidelines.lock.json")).ok();
        let mut next_manifest = current.manifest.clone();
        let next_lock = if unlocking {
            next_manifest.guidelines.mode = Some(cretspec::manifest::GuidelinesMode::WorkingTree);
            next_manifest.guidelines.reference = "main".into();
            None
        } else {
            next_manifest.guidelines.mode = Some(cretspec::manifest::GuidelinesMode::Pinned);
            next_manifest.guidelines.reference = f.lock.reference.clone();
            Some(f.lock.clone())
        };
        let journal = current.spec.join(".local/definition-update.json");
        files::write_json(&journal, &json!({"oldManifest":old_manifest,"oldLock":old_lock,"newManifest":next_manifest,"newLock":next_lock})).unwrap();
        files::write_json(&current.spec.join("project.json"), &next_manifest).unwrap();
        if let Some(lock) = next_lock {
            files::write_json(&current.spec.join("guidelines.lock.json"), &lock).unwrap();
        } else {
            fs::remove_file(current.spec.join("guidelines.lock.json")).unwrap();
        }
        assert!(workspace::info(&current.code(), false, &|_| {}).is_err());
        operations::recover(&current.code()).unwrap();
        assert_eq!(
            fs::read_to_string(current.spec.join("project.json")).unwrap(),
            old_manifest
        );
        assert_eq!(
            fs::read_to_string(current.spec.join("guidelines.lock.json")).ok(),
            old_lock
        );
        assert!(!journal.exists());
    }
}

#[test]
fn unlocking_validates_active_skills_before_changing_definition() {
    let f = Fixture::new();
    let info = f.clone();
    skill_source(
        &info.spec.join("spec/skills"),
        "same-name",
        "Project workflow",
    );
    skill_source(
        &info.editable_guidelines.join("skills"),
        "same-name",
        "Shared workflow",
    );
    let before = fs::read(info.spec.join("project.json")).unwrap();
    assert!(operations::unlock(&info.code(), false).is_err());
    assert_eq!(fs::read(info.spec.join("project.json")).unwrap(), before);
    assert!(info.spec.join("guidelines.lock.json").exists());
}

/// Rewrites the fixture spec as a schema version 2 workspace with an application
/// repository at the legacy code path and an infrastructure repository.
fn v2_fixture() -> Fixture {
    let f = Fixture::new();
    let infra = f.source.join("Infra");
    repo(&infra);
    fs::write(infra.join("README.md"), "# Infra\n").unwrap();
    commit(&infra, "Fixture");
    files::write_json(&f.spec.join("project.json"), &v2_manifest()).unwrap();
    commit(&f.spec, "Declare repositories");
    f
}

fn v2_manifest() -> Value {
    json!({
        "schemaVersion": 2,
        "name": "Sample",
        "specRepository": {"name": "sample-spec", "purpose": "Workspace specification."},
        "repositories": [
            {"name": "app", "url": "../Sample", "path": "Sample", "purpose": "Application code.", "profile": "rust"},
            {"name": "infra", "url": "../Infra", "purpose": "Infrastructure and GitOps."}
        ],
        "guidelines": {"repository": "../Guides", "ref": "v0.1.0"},
        "agents": ["codex", "claude"]
    })
}

fn role_source(info: &workspace::ProjectInfo, name: &str, header: &str, body: &str) -> PathBuf {
    let directory = info.spec.join("spec/roles");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{name}.md"));
    fs::write(&path, format!("---\nname: {name}\n{header}---\n\n{body}\n")).unwrap();
    path
}

#[test]
fn version_two_clones_every_repository_and_reports_them() {
    let f = v2_fixture();
    let info = f.clone();
    assert!(info.code.is_none());
    assert_eq!(
        children(&info.project_root)
            .into_iter()
            .filter(|n| !n.starts_with('.') && !n.ends_with(".md"))
            .collect::<Vec<_>>(),
        ["Guides", "Sample", "Sample-spec", "infra"]
    );
    let infra = info.project_root.join("infra");
    assert_eq!(
        repository::identity(&repository::origin(&infra).unwrap()).unwrap(),
        repository::identity(&f.source.join("Infra").to_string_lossy()).unwrap()
    );
    let names: Vec<_> = info.repositories.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["app", "infra"]);
    let root = fs::read_to_string(info.project_root.join("AGENTS.md")).unwrap();
    assert!(root.contains("- Repository `infra`: `infra`: Infrastructure and GitOps."));
    assert!(root.contains("- Repository `app`: `Sample`: Application code. (profile `rust`)"));
    assert!(root.contains("repository `sample-spec`: `Sample-spec`: Workspace specification."));
    let generated = fs::read_to_string(infra.join("AGENTS.md")).unwrap();
    assert!(generated.contains("- Repository `app`: `../Sample`"));
    git::run(&infra, ["check-ignore", "--quiet", "--", "AGENTS.md"]).unwrap();
    assert_eq!(git::run(&infra, ["status", "--porcelain"]).unwrap(), "");
    let context: Value =
        serde_json::from_str(&ok(f.cli(&["context", &infra.to_string_lossy(), "--json"]))).unwrap();
    assert_eq!(context["project"]["repositories"][1]["name"], "infra");
    assert_eq!(context["project"]["specRepository"]["name"], "sample-spec");
    assert!(context["project"].get("code").is_none());
    assert_eq!(context["repositoryStates"][2]["dirty"], false);
    assert_eq!(context["integration"]["ready"], true);
    let checks = operations::diagnose(&infra);
    assert!(
        checks.iter().all(|c| c.ok),
        "{:?}",
        checks.iter().map(|c| &c.detail).collect::<Vec<_>>()
    );
    assert!(
        checks
            .iter()
            .any(|c| c.name == "Repositories" && c.detail.starts_with("2 declared"))
    );
    let editor: Value = files::read_json(&workspace::editor_workspace(&infra).unwrap()).unwrap();
    let folders: Vec<_> = editor["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(folders, ["Sample", "infra", "Sample-spec", "Guides"]);
}

#[test]
fn version_two_definitions_reject_ambiguous_repositories() {
    let f = v2_fixture();
    let invalid = |change: &dyn Fn(&mut Value)| {
        let mut value = v2_manifest();
        change(&mut value);
        let manifest: Result<cretspec::manifest::Manifest, _> = serde_json::from_value(value);
        manifest.map_or(true, |m| cretspec::manifest::validate(&m, None).is_err())
    };
    assert!(!invalid(&|_| {}));
    assert!(invalid(&|v| v["repositories"][1]["name"] = json!("app")));
    assert!(invalid(
        &|v| v["repositories"][1]["name"] = json!("sample-spec")
    ));
    assert!(invalid(&|v| v["repositories"][1]["path"] = json!("sample")));
    assert!(invalid(&|v| v["repositories"][1]["path"] = json!("roles")));
    assert!(invalid(
        &|v| v["repositories"][1]["path"] = json!("../outside")
    ));
    assert!(invalid(&|v| v["repositories"][1]["path"] = json!(".hidden")));
    assert!(!invalid(
        &|v| v["repositories"][1]["skills"] = json!("spec/skills")
    ));
    for skills in [
        "",
        "/skills",
        "../skills",
        "spec/../skills",
        "spec/.skills",
        "spec\\skills",
        "spec//skills",
        "a/b/c/d/e/f/g/h/i",
    ] {
        assert!(
            invalid(&|v| v["repositories"][1]["skills"] = json!(skills)),
            "{skills}"
        );
    }
    assert!(invalid(&|v| v["repositories"][1]["name"] = json!("Infra")));
    assert!(invalid(
        &|v| v["repositories"][1]["url"] = json!("https://user:secret@example.com/infra.git")
    ));
    assert!(invalid(
        &|v| v["repositories"][1]["url"] = json!("https://user@example.com/infra.git")
    ));
    assert!(invalid(
        &|v| v["repositories"][1]["purpose"] = json!("Two\nlines")
    ));
    assert!(invalid(
        &|v| v["repositories"][1]["run"] = json!("untrusted command")
    ));
    assert!(invalid(&|v| v["code"] = json!({"repository": "../Sample"})));
    assert!(invalid(&|v| v["profile"] = json!("rust")));
    assert!(invalid(&|v| {
        v.as_object_mut().unwrap().remove("repositories");
    }));
    assert!(invalid(&|v| v["schemaVersion"] = json!(4)));
    assert!(invalid(
        &|v| v["repositories"][1]["type"] = json!("guidelines")
    ));
    assert!(invalid(&|v| v["repositories"][1]["priority"] = json!(1)));
    assert!(invalid(&|v| {
        v["schemaVersion"] = json!(1);
        v["code"] = json!({"repository": "../Sample"});
        v["profile"] = json!("rust");
    }));
    let mut duplicate = v2_manifest();
    duplicate["repositories"][1]["url"] = json!("../Sample");
    let duplicate: cretspec::manifest::Manifest = serde_json::from_value(duplicate).unwrap();
    cretspec::manifest::validate(&duplicate, None).unwrap();
    let error = workspace::paths(&f.spec, &duplicate, &f.spec.to_string_lossy())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("already part of the workspace"));
}

#[test]
fn attach_includes_existing_clones_in_place_and_stops_on_problems() {
    let f = v2_fixture();
    let root = f.destination.join("existing");
    fs::create_dir(&root).unwrap();
    let spec = root.join("Sample-spec");
    let app = root.join("Sample");
    let infra = root.join("infra");
    git::clone(&f.spec.to_string_lossy(), &spec).unwrap();
    git::clone(&f.code.to_string_lossy(), &app).unwrap();
    git::run(&app, ["switch", "-c", "feature/local-work"]).unwrap();
    fs::write(app.join("README.md"), "# Uncommitted local work\n").unwrap();
    fs::write(app.join("AGENTS.md"), "# Untracked owner notes\n").unwrap();
    let head = git::run(&app, ["rev-parse", "HEAD"]).unwrap();
    let unchanged = |expected_dirty: &str| {
        assert_eq!(
            fs::read_to_string(app.join("README.md")).unwrap(),
            "# Uncommitted local work\n"
        );
        assert_eq!(
            fs::read_to_string(app.join("AGENTS.md")).unwrap(),
            "# Untracked owner notes\n"
        );
        assert_eq!(git::run(&app, ["rev-parse", "HEAD"]).unwrap(), head);
        assert_eq!(
            git::run(&app, ["symbolic-ref", "--short", "HEAD"]).unwrap(),
            "feature/local-work"
        );
        assert_eq!(
            git::run(&app, ["status", "--porcelain"]).unwrap(),
            expected_dirty
        );
    };
    let dirty = "M README.md\n?? AGENTS.md".to_owned();
    let error = format!(
        "{:#}",
        workspace::attach(None, &spec, false, &|_| {}).unwrap_err()
    );
    assert!(
        error.contains("missing") && error.contains("infra") && error.contains("--clone-missing")
    );
    assert!(!spec.join(".local").exists());
    assert!(!root.join("Guides").exists());
    unchanged(&dirty);
    git::clone(&f.guidelines.to_string_lossy(), &infra).unwrap();
    let error = format!(
        "{:#}",
        workspace::attach(None, &spec, false, &|_| {}).unwrap_err()
    );
    assert!(
        error.contains("does not match") && error.contains("Nothing")
            || error.contains("No repository")
    );
    assert!(!spec.join(".local").exists());
    unchanged(&dirty);
    fs::remove_dir_all(&infra).unwrap();
    let legacy = workspace::attach(Some(&app), &spec, false, &|_| {}).unwrap_err();
    assert!(format!("{legacy:#}").contains("attach <spec>"));
    let undeclared = root.join("notes");
    repo(&undeclared);
    let info = workspace::attach(None, &spec, true, &|_| {}).unwrap();
    assert!(infra.join("README.md").is_file());
    unchanged(&dirty);
    assert!(
        fs::read_to_string(app.join("AGENTS.override.md"))
            .unwrap()
            .contains("Untracked owner notes")
    );
    assert_eq!(
        workspace::undeclared_repositories(&info).unwrap(),
        [undeclared]
    );
    let checks = operations::diagnose(&root);
    assert!(checks.iter().all(|c| c.ok));
    assert!(checks.iter().any(|c| c.detail.contains("undeclared Git repositories") && c.detail.contains("notes")));
    let states = workspace::repository_states(&info).unwrap();
    let app_state = states.iter().find(|s| s.name == "app").unwrap();
    assert_eq!(app_state.branch.as_deref(), Some("feature/local-work"));
    assert!(app_state.dirty);
}

#[test]
fn azure_devops_and_github_origins_identify_the_same_repository() {
    let forms = [
        "git@ssh.dev.azure.com:v3/fabrikam/ATLAS/ATLAS",
        "ssh://git@ssh.dev.azure.com/v3/fabrikam/ATLAS/ATLAS",
        "https://dev.azure.com/fabrikam/ATLAS/_git/ATLAS",
        "https://dev.azure.com/Fabrikam/atlas/_git/atlas",
        "https://fabrikam.visualstudio.com/ATLAS/_git/ATLAS",
        "https://fabrikam.visualstudio.com/DefaultCollection/ATLAS/_git/ATLAS",
        "fabrikam@vs-ssh.visualstudio.com:v3/fabrikam/ATLAS/ATLAS",
    ];
    let expected = repository::identity(forms[0]).unwrap();
    for form in forms {
        assert_eq!(repository::identity(form).unwrap(), expected, "{form}");
    }
    let with_user =
        repository::without_user("https://fabrikam@dev.azure.com/fabrikam/ATLAS/_git/ATLAS")
            .unwrap();
    assert_eq!(with_user, "https://dev.azure.com/fabrikam/ATLAS/_git/ATLAS");
    assert_eq!(repository::identity(&with_user).unwrap(), expected);
    let password =
        repository::without_user("https://user:secret@dev.azure.com/o/p/_git/r").unwrap_err();
    assert!(!format!("{password:#}").contains("secret"));
    assert_ne!(
        repository::identity("git@ssh.dev.azure.com:v3/fabrikam/ATLAS/Other").unwrap(),
        expected
    );
    assert_eq!(
        repository::identity("git@github.com:owner/homelab.git").unwrap(),
        repository::identity("https://github.com/owner/homelab").unwrap()
    );
}

#[test]
fn combined_spec_and_code_repository_keeps_its_existing_specification() {
    let f = Fixture::new();
    let root = f.destination.join("combined");
    let app = root.join("app");
    let infra = root.join("infra");
    repo(&app);
    fs::create_dir_all(app.join("spec/stories")).unwrap();
    fs::write(app.join("spec/README.md"), "# Application specification\n").unwrap();
    fs::write(app.join("spec/stories/S-001.md"), "# Existing story\n").unwrap();
    fs::write(app.join("Program.cs"), "// code\n").unwrap();
    fs::write(app.join("AGENTS.md"), "# Application agent contract\n").unwrap();
    fs::write(app.join("CLAUDE.md"), "Read AGENTS.md first.\n").unwrap();
    commit(&app, "Existing application");
    repo(&infra);
    fs::write(infra.join("README.md"), "# Infra\n").unwrap();
    commit(&infra, "Infra");
    git::run(
        &infra,
        [
            "remote",
            "add",
            "origin",
            "https://org@dev.azure.com/org/Platform/_git/infra",
        ],
    )
    .unwrap();
    let guidelines = f.guidelines.to_string_lossy().into_owned();
    let declared = ["infra".to_owned()];
    let options = |existing_spec| operations::InitOptions {
        directory: &app,
        name: "Combined",
        code: None,
        guidelines: &guidelines,
        reference: None,
        pinned: false,
        profile: Some("rust"),
        repositories: &declared,
        existing_spec,
    };
    let error = operations::initialize(options(false)).unwrap_err();
    assert!(format!("{error:#}").contains("--existing-spec"));
    operations::initialize(options(true)).unwrap();
    let definition: Value = files::read_json(&app.join("project.json")).unwrap();
    assert_eq!(definition["schemaVersion"], 2);
    assert_eq!(
        definition["specRepository"],
        json!({"name": "app", "profile": "rust"})
    );
    assert_eq!(
        definition["repositories"],
        json!([{"name": "infra", "url": "https://dev.azure.com/org/Platform/_git/infra"}])
    );
    assert_eq!(children(&app.join("spec")), ["README.md", "stories"]);
    assert_eq!(
        fs::read_to_string(app.join("spec/stories/S-001.md")).unwrap(),
        "# Existing story\n"
    );
    let info = workspace::attach(None, &app, false, &|_| {}).unwrap();
    assert!(info.code.is_none());
    assert_eq!(info.spec_repository.name, "app");
    assert_eq!(
        fs::read_to_string(app.join("AGENTS.md")).unwrap(),
        "# Application agent contract\n"
    );
    assert!(
        fs::read_to_string(app.join("AGENTS.override.md"))
            .unwrap()
            .starts_with("# Application agent contract")
    );
    assert_eq!(
        fs::read_to_string(app.join("CLAUDE.md")).unwrap(),
        "Read AGENTS.md first.\n"
    );
    assert!(!app.join("CLAUDE.local.md").exists());
    assert_eq!(
        git::run(&app, ["status", "--porcelain"]).unwrap(),
        "?? project.json"
    );
    fs::write(app.join("AGENTS.md"), "# Changed contract\n").unwrap();
    let stale = format!("{:#}", agents::check(&info).unwrap_err());
    assert!(
        stale.contains("tracked") && stale.contains("changed since the last sync"),
        "{stale}"
    );
}

#[test]
fn roles_generate_separate_entry_points_without_changing_shared_files() {
    let f = v2_fixture();
    let info = f.clone();
    skill_source(
        &info.spec.join("spec/skills"),
        "release-check",
        "Check a release.",
    );
    role_source(
        &info,
        "operations",
        "description: Operate the system and maintain the backlog.\nrepositories: [sample-spec, infra]\nskills: []\n",
        "Investigate system status only when asked.",
    );
    role_source(
        &info,
        "app-dev",
        "description: Develop the application and related infrastructure.\nrepositories: [app, infra]\n",
        "Keep application code and infrastructure in their own repositories.",
    );
    agents::sync(&info).unwrap();
    let operations_dir = info.project_root.join("roles").join("operations");
    let development = info.project_root.join("roles").join("app-dev");
    let codex = fs::read_to_string(operations_dir.join("AGENTS.md")).unwrap();
    assert!(codex.starts_with("# CretSpec workspace"));
    assert!(codex.contains("## Role: operations"));
    assert!(codex.contains("- `infra`: `../../infra`"));
    assert!(codex.contains("Investigate system status only when asked."));
    assert!(codex.contains("not a security boundary"));
    assert!(!operations_dir.join("CLAUDE.md").exists());
    assert_eq!(
        children(&operations_dir.join(".claude/skills")),
        ["cspec-workspace"]
    );
    assert_eq!(
        children(&development.join(".agents/skills")),
        ["cspec-workspace", "release-check"]
    );
    for shared in [
        info.project_root.join("AGENTS.md"),
        info.project_root.join("infra/AGENTS.md"),
        info.spec.join("AGENTS.md"),
    ] {
        let text = fs::read_to_string(shared).unwrap();
        assert!(!text.contains("## Role:"));
        assert!(text.contains("`app-dev`") && text.contains("`operations`"));
    }
    agents::check(&info).unwrap();
    let shared_before = fs::read(info.project_root.join("AGENTS.md")).unwrap();
    let development_before = fs::read(development.join("AGENTS.md")).unwrap();
    role_source(
        &info,
        "operations",
        "description: Operate the system and maintain the backlog.\nrepositories: [sample-spec, infra]\nskills: []\n",
        "Investigate system status only when asked. Never change the cluster.",
    );
    let result = agents::sync(&info).unwrap();
    // Only the changed role's AGENTS.md changes.
    assert_eq!(result.written, 1);
    assert_eq!(
        fs::read(info.project_root.join("AGENTS.md")).unwrap(),
        shared_before
    );
    assert_eq!(
        fs::read(development.join("AGENTS.md")).unwrap(),
        development_before
    );
    let state = fs::read(info.spec.join(".local/agents-state.json")).unwrap();
    let context: Value = serde_json::from_str(&ok(f.cli(&[
        "context",
        &info.spec.to_string_lossy(),
        "--json",
        "--role",
        "app-dev",
    ])))
    .unwrap();
    assert_eq!(context["role"]["entryPoint"], json!(development));
    assert_eq!(
        context["role"]["additionalDirectories"],
        json!([
            info.project_root.join("Sample"),
            info.project_root.join("infra")
        ])
    );
    assert_eq!(
        context["role"]["skills"],
        json!(["cspec-workspace", "release-check"])
    );
    assert_eq!(context["roles"].as_array().unwrap().len(), 2);
    assert_eq!(
        fs::read(info.spec.join(".local/agents-state.json")).unwrap(),
        state
    );
    assert!(
        !f.cli(&["context", &info.spec.to_string_lossy(), "--role", "unknown"])
            .status
            .success()
    );
    let operations_before = fs::read(operations_dir.join("AGENTS.md")).unwrap();
    let source = role_source(
        &info,
        "operations",
        "description: Broken.\nrepositories: [unknown]\n",
        "Body.",
    );
    assert!(format!("{:#}", agents::sync(&info).unwrap_err()).contains("unknown repository"));
    role_source(
        &info,
        "operations",
        "description: Broken.\nskills: [missing]\n",
        "Body.",
    );
    assert!(format!("{:#}", agents::sync(&info).unwrap_err()).contains("not active"));
    fs::write(
        &source,
        "---\nname: operations\ndescription: Unknown field.\nscope: all\n---\n\nBody.\n",
    )
    .unwrap();
    assert!(agents::sync(&info).is_err());
    assert_eq!(
        fs::read(operations_dir.join("AGENTS.md")).unwrap(),
        operations_before
    );
    role_source(
        &info,
        "operations",
        "description: Large role.\n",
        &"Detailed procedure. ".repeat(2000),
    );
    agents::sync(&info).unwrap();
    assert!(
        cretspec::agents::size_warnings(&info)
            .iter()
            .any(|w| w.contains("32 KiB"))
    );
    fs::remove_file(info.spec.join("spec/roles/app-dev.md")).unwrap();
    agents::sync(&info).unwrap();
    assert!(!development.exists());
    assert!(operations_dir.join("AGENTS.md").is_file());
    agents::check(&info).unwrap();
}

#[test]
fn version_one_projects_can_declare_their_repository_by_name() {
    let f = Fixture::new();
    let info = f.clone();
    let mut definition = v2_manifest();
    definition["repositories"] = json!([{"name": "app", "url": "../Sample", "path": "Sample"}]);
    definition["agents"] = json!(["codex", "claude", "copilot", "cursor"]);
    files::write_json(&info.spec.join("project.json"), &definition).unwrap();
    let converted = workspace::info(&info.project_root, false, &|_| {}).unwrap();
    assert!(agents::check(&converted).is_err());
    agents::sync(&converted).unwrap();
    agents::check(&converted).unwrap();
    assert!(
        fs::read_to_string(info.code().join("AGENTS.md"))
            .unwrap()
            .contains("- Repository `app`: `../Sample`")
    );
    let state: Value = files::read_json(&info.spec.join(".local/agents-state.json")).unwrap();
    let keys: Vec<_> = state["files"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert!(keys.iter().any(|k| k == "repo:Sample/AGENTS.md"));
    assert!(!keys.iter().any(|k| k.starts_with("code/")));
}

#[cfg(unix)]
#[test]
fn discovery_outside_a_workspace_ignores_inaccessible_directories() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let start = temp.path().join("work");
    let private = temp.path().join("private");
    fs::create_dir(&start).unwrap();
    fs::create_dir(&private).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o000)).unwrap();
    let error = workspace::discover_spec(&start);
    fs::set_permissions(&private, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(format!("{:#}", error.unwrap_err()).contains("No project spec found"));
}

/// The fixture's infrastructure repository declares its own skill directory.
fn repository_skills_fixture() -> (Fixture, workspace::ProjectInfo) {
    let f = v2_fixture();
    let infra = f.source.join("Infra");
    skill_source(
        &infra.join("spec/skills"),
        "infra-runbook",
        "Run the infrastructure.",
    );
    commit(&infra, "Add a repository skill");
    let mut manifest = v2_manifest();
    manifest["repositories"][1]["skills"] = json!("spec/skills");
    manifest["repositories"][0]["skills"] = json!("docs/skills");
    files::write_json(&f.spec.join("project.json"), &manifest).unwrap();
    commit(&f.spec, "Declare repository skills");
    let info = f.clone();
    (f, info)
}

#[test]
fn repositories_own_skills_next_to_project_and_shared_skills() {
    let (f, info) = repository_skills_fixture();
    let infra = info.project_root.join("infra");
    // The application's declared directory does not exist yet: it has no skills.
    assert!(!info.project_root.join("Sample/docs").exists());
    for base in [
        info.project_root.clone(),
        info.spec.clone(),
        info.project_root.join("Sample"),
        infra.clone(),
    ] {
        assert_eq!(
            children(&base.join(".claude/skills")),
            ["cspec-workspace", "infra-runbook"]
        );
    }
    assert_eq!(git::run(&infra, ["status", "--porcelain"]).unwrap(), "");
    let instructions = fs::read_to_string(info.project_root.join("AGENTS.md")).unwrap();
    assert!(instructions.contains(
        "repository's skill directory and are committed with it: `app` (`Sample/docs/skills`), `infra` (`infra/spec/skills`)."
    ));
    assert!(!instructions.contains("needs a skill directory declared"));
    let list: Value = serde_json::from_str(&ok(f.cli(&[
        "skill",
        "list",
        &info.spec.to_string_lossy(),
        "--json",
    ])))
    .unwrap();
    let runbook = list["active"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "infra-runbook")
        .unwrap();
    assert_eq!(runbook["scope"], "repository");
    assert_eq!(runbook["repository"], "infra");
    let context: Value = serde_json::from_str(&ok(f.cli(&[
        "context",
        &info.spec.to_string_lossy(),
        "--json",
    ])))
    .unwrap();
    assert_eq!(
        context["skillSources"]["repositories"]["infra"],
        json!(infra.join("spec").join("skills"))
    );
    assert_eq!(
        context["project"]["repositories"][1]["skills"],
        json!(infra.join("spec").join("skills"))
    );

    // Roles select repository skills like any other skill.
    role_source(
        &info,
        "operations",
        "description: Operate the system.\nrepositories: [infra]\nskills: [infra-runbook]\n",
        "Operate.",
    );
    role_source(
        &info,
        "app-dev",
        "description: Develop the application.\nskills: []\n",
        "Develop.",
    );
    agents::sync(&info).unwrap();
    let roles = info.project_root.join("roles");
    assert_eq!(
        children(&roles.join("operations/.agents/skills")),
        ["cspec-workspace", "infra-runbook"]
    );
    assert_eq!(
        children(&roles.join("app-dev/.agents/skills")),
        ["cspec-workspace"]
    );

    // A collision with a project skill names both sources and changes nothing.
    let output = infra.join(".agents/skills/infra-runbook/SKILL.md");
    let before = fs::read(&output).unwrap();
    let collision = skill_source(
        &info.spec.join("spec/skills"),
        "infra-runbook",
        "Project copy.",
    );
    let error = format!("{:#}", agents::sync(&info).unwrap_err());
    assert!(
        error.contains("the project source and repository `infra`"),
        "{error}"
    );
    assert_eq!(fs::read(&output).unwrap(), before);
    fs::remove_dir_all(collision).unwrap();

    // Creating a repository skill writes only that skill, creating missing directories.
    let app = info.project_root.join("Sample");
    let created: Value = serde_json::from_str(&ok(f.cli(&[
        "skill",
        "create",
        "app-release",
        "--scope",
        "repository",
        "--repository",
        "app",
        "--description",
        "Release the application.",
        "--location",
        &info.spec.to_string_lossy(),
        "--json",
    ])))
    .unwrap();
    assert_eq!(created["repository"], "app");
    assert_eq!(
        created["source"],
        json!(app.join("docs").join("skills").join("app-release"))
    );
    assert_eq!(
        git::run(&app, ["status", "--porcelain", "--untracked-files=all"]).unwrap(),
        "?? docs/skills/app-release/SKILL.md"
    );
    agents::sync(&info).unwrap();
    assert!(infra.join(".claude/skills/app-release/SKILL.md").is_file());
    assert!(
        !f.cli(&[
            "skill",
            "create",
            "other",
            "--scope",
            "repository",
            "--repository",
            "sample-spec",
            "--description",
            "Example.",
            "--location",
            &info.spec.to_string_lossy(),
        ])
        .status
        .success()
    );
    assert!(skills::create(&info, "other", skills::Scope::Repository, None, "Example.").is_err());
    assert!(
        skills::create(
            &info,
            "other",
            skills::Scope::Project,
            Some("infra"),
            "Example."
        )
        .is_err()
    );

    // Removing a repository skill removes only its copies.
    fs::remove_dir_all(app.join("docs/skills/app-release")).unwrap();
    agents::sync(&info).unwrap();
    assert!(!infra.join(".claude/skills/app-release/SKILL.md").exists());
    assert!(
        infra
            .join(".claude/skills/infra-runbook/SKILL.md")
            .is_file()
    );
    agents::check(&info).unwrap();
}

#[cfg(unix)]
#[test]
fn linked_repository_skill_directories_are_rejected() {
    let (f, info) = repository_skills_fixture();
    let infra = info.project_root.join("infra");
    let elsewhere = f.root.join("elsewhere");
    skill_source(
        &elsewhere.join("skills"),
        "outside",
        "Outside the repository.",
    );
    fs::rename(infra.join("spec"), f.root.join("moved-spec")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, infra.join("spec")).unwrap();
    let error = format!("{:#}", agents::sync(&info).unwrap_err());
    assert!(error.contains("not a link"), "{error}");
    assert!(!info.project_root.join(".claude/skills/outside").exists());
}

#[test]
fn a_branch_that_tracks_a_generated_entry_point_takes_it_over() {
    let f = v2_fixture();
    let info = f.clone();
    let infra = info.project_root.join("infra");
    let generated = fs::read_to_string(infra.join("AGENTS.md")).unwrap();
    assert!(generated.starts_with("# CretSpec workspace"));
    // Without a declared repository skill directory, the guidance says how to add one.
    assert!(generated.contains("needs a skill directory declared for that repository"));
    git::run(&infra, ["checkout", "-q", "-b", "with-agents"]).unwrap();
    fs::write(infra.join("AGENTS.md"), "# Repository instructions\n").unwrap();
    git::run(&infra, ["add", "--force", "AGENTS.md"]).unwrap();
    commit(&infra, "Track AGENTS.md");
    git::run(&infra, ["checkout", "-q", "main"]).unwrap();
    agents::sync(&info).unwrap();
    assert_eq!(
        fs::read_to_string(infra.join("AGENTS.md")).unwrap(),
        generated
    );
    // Git replaces the ignored generated file with the tracked one.
    git::run(&infra, ["checkout", "-q", "with-agents"]).unwrap();
    // Git may check the file out with CRLF line endings on Windows.
    let tracked = fs::read_to_string(infra.join("AGENTS.md")).unwrap();
    assert_eq!(tracked.replace("\r\n", "\n"), "# Repository instructions\n");
    let error = format!("{:#}", agents::check(&info).unwrap_err());
    assert!(error.contains("Git now tracks"), "{error}");
    let result = agents::sync(&info).unwrap();
    assert_eq!(result.released, [infra.join("AGENTS.md")]);
    assert_eq!(
        fs::read_to_string(infra.join("AGENTS.md")).unwrap(),
        tracked
    );
    let local = fs::read_to_string(infra.join("AGENTS.override.md")).unwrap();
    assert!(local.starts_with(&tracked));
    assert!(local.contains("# CretSpec workspace"));
    assert_eq!(git::run(&infra, ["status", "--porcelain"]).unwrap(), "");
    agents::check(&info).unwrap();
    // Back on a branch without it, CretSpec generates AGENTS.md again.
    git::run(&infra, ["checkout", "-q", "main"]).unwrap();
    assert!(!infra.join("AGENTS.md").exists());
    agents::sync(&info).unwrap();
    assert_eq!(
        fs::read_to_string(infra.join("AGENTS.md")).unwrap(),
        generated
    );
    assert!(!infra.join("AGENTS.override.md").exists());
    agents::check(&info).unwrap();
}

#[test]
fn invalid_frontmatter_names_the_line_field_and_fix() {
    let f = v2_fixture();
    let info = f.clone();
    role_source(
        &info,
        "operations",
        "description: Run the company's IT: Microsoft 365 and Azure.\n",
        "Operate.",
    );
    let error = format!("{:#}", agents::sync(&info).unwrap_err());
    assert!(error.contains("operations.md"), "{error}");
    assert!(error.contains("at line 3, field `description`"), "{error}");
    assert!(
        error.contains("Quote a value that contains a colon"),
        "{error}"
    );
    role_source(
        &info,
        "operations",
        "description: \"Run the company's IT: Microsoft 365 and Azure.\"\n",
        "Operate.",
    );
    agents::sync(&info).unwrap();
    let skill = skill_source(&info.spec.join("spec/skills"), "broken", "Body.");
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: broken\ndescription: Use it: always.\n---\n\nBody.\n",
    )
    .unwrap();
    let error = format!("{:#}", agents::sync(&info).unwrap_err());
    assert!(
        error.contains("Invalid skill frontmatter at line 3, field `description`"),
        "{error}"
    );
}

/// A schema version 3 workspace: the fixture's application and infrastructure, a scoped
/// guidelines reference `kit`, and a referenced project `child` with its own pinned
/// guidelines and a library repository.
fn tree_fixture() -> (Fixture, String) {
    let f = v2_fixture();
    let kit = f.source.join("Kit");
    repo(&kit);
    fs::create_dir_all(kit.join("guidelines")).unwrap();
    fs::write(kit.join("README.md"), "# Kit\n").unwrap();
    fs::write(kit.join("guidelines/principles.md"), "# Kit rules\n").unwrap();
    skill_source(&kit.join("skills"), "kit-skill", "Kit.");
    skill_source(&kit.join("skills"), "shared-name", "From kit.");
    commit(&kit, "Fixture");
    let child_kit = f.source.join("ChildKit");
    repo(&child_kit);
    fs::write(child_kit.join("README.md"), "# Child kit\n").unwrap();
    skill_source(
        &child_kit.join("skills"),
        "shared-name",
        "From the child kit.",
    );
    let pinned = commit(&child_kit, "Fixture");
    git::run(&child_kit, ["tag", "v1"]).unwrap();
    let lib = f.source.join("Lib");
    repo(&lib);
    fs::write(lib.join("README.md"), "# Lib\n").unwrap();
    commit(&lib, "Fixture");
    let child = f.source.join("Child-spec");
    repo(&child);
    fs::create_dir_all(child.join("spec")).unwrap();
    fs::write(child.join("spec/project-rules.md"), "# Child rules\n").unwrap();
    skill_source(&child.join("spec/skills"), "child-skill", "Child.");
    files::write_json(
        &child.join("project.json"),
        &json!({
            "schemaVersion": 2,
            "name": "Child",
            "specRepository": {"name": "child-spec", "purpose": "The child's specification."},
            "repositories": [{"name": "lib", "url": "../Lib", "path": "Lib", "purpose": "Library."}],
            "guidelines": {"repository": "../ChildKit", "ref": "v1"},
            "agents": ["codex"]
        }),
    )
    .unwrap();
    files::write_json(
        &child.join("guidelines.lock.json"),
        &json!({"schemaVersion": 1, "ref": "v1", "commit": pinned}),
    )
    .unwrap();
    commit(&child, "Fixture");
    files::write_json(&f.spec.join("project.json"), &tree_manifest()).unwrap();
    fs::write(f.spec.join("spec/project-rules.md"), "# Rules\n").unwrap();
    commit(&f.spec, "Reference guidelines and a project");
    (f, pinned)
}

fn tree_manifest() -> Value {
    let mut value = v2_manifest();
    value["schemaVersion"] = json!(3);
    let repositories = value["repositories"].as_array_mut().unwrap();
    repositories.push(json!({"name": "kit", "type": "guidelines", "url": "../Kit", "path": "Kit", "ref": "main", "scope": ["app"]}));
    repositories.push(json!({"name": "child", "type": "project", "url": "../Child-spec", "path": "Child-spec", "purpose": "A referenced project."}));
    value
}

#[test]
fn references_resolve_a_tree_with_precedence_scope_and_context_files() {
    let (f, pinned) = tree_fixture();
    let info = f.clone();
    let root = &info.project_root;
    assert_eq!(
        children(root)
            .into_iter()
            .filter(|n| !n.starts_with('.') && !n.ends_with(".md"))
            .collect::<Vec<_>>(),
        [
            "Child-spec",
            "ChildKit",
            "Guides",
            "Kit",
            "Lib",
            "Sample",
            "Sample-spec",
            "infra"
        ]
    );
    assert!(
        info.spec
            .join(".local/guidelines")
            .join(&pinned)
            .join("README.md")
            .is_file()
    );
    assert_eq!(
        git::run(&root.join("Kit"), ["symbolic-ref", "--short", "HEAD"]).unwrap(),
        "main"
    );

    let overview = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(
        overview.contains("listed from highest to lowest precedence"),
        "{overview}"
    );
    assert!(
        overview.contains("1. Project rules: `Sample-spec/spec/project-rules.md`"),
        "{overview}"
    );
    assert!(
        overview.contains("2. Shared guidelines `Guides`: `Sample-spec/.local/guidelines/"),
        "{overview}"
    );
    assert!(overview.contains("3. Guidelines `kit` (applies in `Kit`, `Sample`): `Kit/README.md`, `Kit/guidelines/principles.md`"), "{overview}");
    assert!(overview.contains("4. Referenced project `child` (applies in `Child-spec`, `ChildKit`, `Lib`): read its context file `Sample-spec/.local/context/Child-spec.md`"), "{overview}");
    assert!(
        overview.contains(
            "- Guidelines `kit`: `Kit`: purpose not described; working tree (branch `main`)"
        ),
        "{overview}"
    );
    assert!(
        overview.contains("- Referenced project `child`: `Child-spec`: A referenced project."),
        "{overview}"
    );
    assert!(
        overview.contains("- Repository `lib` of referenced project `Child`: `Lib`: Library."),
        "{overview}"
    );

    let app = fs::read_to_string(root.join("Sample/AGENTS.md")).unwrap();
    assert!(
        app.contains("3. Guidelines `kit`: `../Kit/README.md`"),
        "{app}"
    );
    assert!(!app.contains("context file"), "{app}");
    let infra = fs::read_to_string(root.join("infra/AGENTS.md")).unwrap();
    assert!(
        !infra.contains("Kit/README.md") && !infra.contains("context file"),
        "{infra}"
    );
    let lib = fs::read_to_string(root.join("Lib/AGENTS.md")).unwrap();
    assert!(lib.contains("3. Referenced project `child`: read its context file `../Sample-spec/.local/context/Child-spec.md`"), "{lib}");
    assert_eq!(
        git::run(&root.join("Lib"), ["status", "--porcelain"]).unwrap(),
        ""
    );

    // Inside the referenced project, commands still act on the workspace.
    let canonical = |path: PathBuf| fs::canonicalize(path).unwrap();
    assert_eq!(
        canonical(workspace::find_spec(&root.join("Child-spec/spec")).unwrap()),
        canonical(info.spec.clone())
    );
    assert_eq!(
        canonical(workspace::find_spec(root).unwrap()),
        canonical(info.spec.clone())
    );
    let context = fs::read_to_string(info.spec.join(".local/context/Child-spec.md")).unwrap();
    assert!(
        context.starts_with("# Referenced project `Child`"),
        "{context}"
    );
    assert!(
        context.contains("1. Project rules: `Child-spec/spec/project-rules.md`"),
        "{context}"
    );
    assert!(
        context.contains(&format!(
            "2. Shared guidelines `ChildKit`: `Sample-spec/.local/guidelines/{pinned}/README.md`"
        )),
        "{context}"
    );
    assert!(
        context.contains("- Repository `lib`: `Lib`: Library."),
        "{context}"
    );

    let inventory = skills::inventory(&info).unwrap();
    let origin = |name: &str| {
        inventory
            .active
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.origin())
            .unwrap()
    };
    assert_eq!(origin("kit-skill"), "guidelines `kit`");
    assert_eq!(
        origin("child-skill"),
        "the project source of referenced project `Child`"
    );
    assert_eq!(origin("shared-name"), "guidelines `kit`");
    assert_eq!(
        inventory.warnings,
        [
            "Skill 'shared-name' from guidelines `kit` overrides the one from the active shared source of referenced project `Child`"
        ]
    );
    assert!(
        root.join("Lib/.agents/skills/child-skill/SKILL.md")
            .is_file()
    );

    let checks = operations::diagnose(root);
    assert!(
        checks.iter().all(|c| c.ok),
        "{:?}",
        checks.iter().map(|c| &c.detail).collect::<Vec<_>>()
    );
    let references = checks.iter().find(|c| c.name == "References").unwrap();
    assert!(
        references.detail.starts_with(
            "1 referenced project and 3 guidelines sources resolved. Warning: Skill 'shared-name'"
        ),
        "{}",
        references.detail
    );
    let json: Value =
        serde_json::from_str(&ok(f.cli(&["context", &root.to_string_lossy(), "--json"]))).unwrap();
    assert_eq!(json["project"]["tree"]["projects"][1]["name"], "Child");
    assert_eq!(
        json["instructionLayers"][3]["label"],
        "Referenced project `child`"
    );
    assert_eq!(json["integration"]["ready"], true);

    // A priority moves the referenced project, with everything it brings, above Guides.
    let mut value = tree_manifest();
    value["repositories"][3]["priority"] = json!(1);
    files::write_json(&info.spec.join("project.json"), &value).unwrap();
    ok(f.cli(&["sync", &root.to_string_lossy()]));
    let overview = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(
        overview.contains("2. Referenced project `child`"),
        "{overview}"
    );
    assert!(
        overview.contains("3. Shared guidelines `Guides`"),
        "{overview}"
    );
}

#[test]
fn referenced_projects_reject_cycles_and_keep_their_own_context() {
    let (f, _) = tree_fixture();
    // On its own, the referenced project has only its own context.
    let alone = f.destination.join("alone");
    let child = workspace::clone_project(
        &f.source.join("Child-spec").to_string_lossy(),
        Some(&alone),
        None,
        &f.destination,
        &|_| {},
    )
    .unwrap();
    let own = fs::read_to_string(child.project_root.join("AGENTS.md")).unwrap();
    assert!(!own.contains("Sample") && !own.contains("Kit/"), "{own}");
    assert!(
        own.contains("Project rules take precedence over shared guidance"),
        "{own}"
    );

    // The child referencing the workspace that references it is a cycle.
    let source = f.source.join("Child-spec");
    let mut manifest: Value = files::read_json(&source.join("project.json")).unwrap();
    manifest["schemaVersion"] = json!(3);
    manifest["repositories"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "parent", "type": "project", "url": "../Sample-spec"}));
    files::write_json(&source.join("project.json"), &manifest).unwrap();
    commit(&source, "Reference the parent");
    let error = workspace::clone_project(
        &f.spec.to_string_lossy(),
        None,
        None,
        &f.destination,
        &|_| {},
    )
    .err()
    .unwrap();
    let error = format!("{error:#}");
    assert!(
        error.contains("Reference cycle: Sample -> Child -> Sample"),
        "{error}"
    );
    assert!(!f.destination.join("Sample/AGENTS.md").exists());

    // A project cannot reference its own spec either.
    let mut value = tree_manifest();
    value["repositories"][3]["url"] = json!("../Sample-spec");
    let manifest: cretspec::manifest::Manifest = serde_json::from_value(value).unwrap();
    let error = workspace::paths(&f.spec, &manifest, &f.spec.to_string_lossy())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("already part of the workspace"));
}

#[test]
fn missing_nested_repositories_are_reported_and_can_be_cloned() {
    let (f, _) = tree_fixture();
    let info = f.clone();
    let root = info.project_root.clone();
    fs::remove_dir_all(root.join("Lib")).unwrap();
    let output = ok(f.cli(&["sync", &root.to_string_lossy()]));
    assert!(
        output.contains("Warning: Reference lib of project Child is missing"),
        "{output}"
    );
    let checks = operations::diagnose(&root);
    assert!(
        checks.iter().all(|c| c.ok),
        "{:?}",
        checks.iter().map(|c| &c.detail).collect::<Vec<_>>()
    );
    workspace::attach(None, &info.spec, true, &|_| {}).unwrap();
    assert!(root.join("Lib/AGENTS.md").is_file());
    let info = workspace::info(&root, false, &|_| {}).unwrap();
    assert!(info.tree.warnings.is_empty(), "{:?}", info.tree.warnings);
}

#[test]
fn migration_keeps_the_generated_context_and_rejects_typed_fields_in_version_two() {
    let f = v2_fixture();
    let info = f.clone();
    let read = |path: &Path| fs::read(path).unwrap();
    let before = [
        info.project_root.join("AGENTS.md"),
        info.project_root.join("infra/AGENTS.md"),
    ]
    .map(|p| read(&p));
    assert!(
        ok(f.cli(&[
            "project",
            "migrate",
            &info.project_root.to_string_lossy(),
            "--preview"
        ]))
        .contains("2 -> 3")
    );
    let value: Value = files::read_json(&info.spec.join("project.json")).unwrap();
    assert_eq!(value["schemaVersion"], 2);
    ok(f.cli(&["project", "migrate", &info.project_root.to_string_lossy()]));
    let value: Value = files::read_json(&info.spec.join("project.json")).unwrap();
    assert_eq!(value["schemaVersion"], 3);
    let after = [
        info.project_root.join("AGENTS.md"),
        info.project_root.join("infra/AGENTS.md"),
    ]
    .map(|p| read(&p));
    assert_eq!(before, after);
    assert!(
        ok(f.cli(&["project", "migrate", &info.project_root.to_string_lossy()]))
            .contains("already uses schemaVersion 3")
    );
    assert!(
        operations::diagnose(&info.project_root)
            .iter()
            .all(|c| c.ok)
    );

    let legacy = Fixture::new();
    let info = legacy.clone();
    let error = operations::migrate(&info.project_root, false).unwrap_err();
    assert!(format!("{error:#}").contains("Declare it by name first"));
}

#[test]
fn a_three_level_tree_clones_shared_guidelines_once_with_a_snapshot_per_commit() {
    let (f, _) = tree_fixture();
    let kit = f.source.join("Kit");
    let first = git::run(&kit, ["rev-parse", "HEAD"]).unwrap();
    git::run(&kit, ["tag", "k1"]).unwrap();
    fs::write(kit.join("README.md"), "# Kit, second version\n").unwrap();
    let second = commit(&kit, "Second version");
    git::run(&kit, ["tag", "k2"]).unwrap();
    // The grandchild pins its own guidelines, Kit, at the second version.
    let grand = f.source.join("Grand-spec");
    repo(&grand);
    fs::create_dir_all(grand.join("spec")).unwrap();
    fs::write(grand.join("spec/project-rules.md"), "# Grand rules\n").unwrap();
    files::write_json(
        &grand.join("project.json"),
        &json!({"schemaVersion": 2, "name": "Grand", "repositories": [],
            "guidelines": {"repository": "../Kit", "ref": "k2"}, "agents": ["codex"]}),
    )
    .unwrap();
    files::write_json(
        &grand.join("guidelines.lock.json"),
        &json!({"schemaVersion": 1, "ref": "k2", "commit": second}),
    )
    .unwrap();
    commit(&grand, "Fixture");
    // The child pins Kit at the first version and references the grandchild.
    let child = f.source.join("Child-spec");
    let mut manifest: Value = files::read_json(&child.join("project.json")).unwrap();
    manifest["schemaVersion"] = json!(3);
    let repositories = manifest["repositories"].as_array_mut().unwrap();
    repositories.push(
        json!({"name": "kit", "type": "guidelines", "url": "../Kit", "ref": "k1", "commit": first}),
    );
    repositories.push(json!({"name": "grand", "type": "project", "url": "../Grand-spec"}));
    files::write_json(&child.join("project.json"), &manifest).unwrap();
    commit(&child, "Reference the grandchild");

    let info = f.clone();
    let root = &info.project_root;
    assert!(info.tree.warnings.is_empty(), "{:?}", info.tree.warnings);
    assert_eq!(info.tree.projects.len(), 3);
    assert_eq!(info.tree.projects[2].depth, 2);
    let kits: Vec<_> = children(root)
        .into_iter()
        .filter(|n| n.contains("Kit") && n != "ChildKit")
        .collect();
    assert_eq!(kits, ["Kit"]);
    for commit in [&first, &second] {
        assert!(
            info.spec
                .join(".local/guidelines")
                .join(commit)
                .join("README.md")
                .is_file()
        );
    }
    let child_context = fs::read_to_string(info.spec.join(".local/context/Child-spec.md")).unwrap();
    assert!(
        child_context.contains(&format!(
            "Guidelines `kit`: `Sample-spec/.local/guidelines/{first}/README.md`"
        )),
        "{child_context}"
    );
    assert!(child_context.contains("Referenced project `grand` (applies in `Kit`, `grand`): read its context file `Sample-spec/.local/context/grand.md`"), "{child_context}");
    let grand_context = fs::read_to_string(info.spec.join(".local/context/grand.md")).unwrap();
    assert!(
        grand_context.contains(&format!(
            "Shared guidelines `Kit`: `Sample-spec/.local/guidelines/{second}/README.md`"
        )),
        "{grand_context}"
    );
    let grand_agents = fs::read_to_string(root.join("grand/AGENTS.md")).unwrap();
    assert!(
        grand_agents.contains("Referenced project `child`: read its context file"),
        "{grand_agents}"
    );
    let checks = operations::diagnose(root);
    assert!(
        checks.iter().all(|c| c.ok),
        "{:?}",
        checks.iter().map(|c| &c.detail).collect::<Vec<_>>()
    );
}

/// Adds a schema version 3 project spec with the given references to the fixture sources.
fn project_source(f: &Fixture, directory: &str, name: &str, repositories: Value) -> PathBuf {
    let path = f.source.join(directory);
    repo(&path);
    fs::create_dir_all(path.join("spec")).unwrap();
    fs::write(
        path.join("spec/project-rules.md"),
        format!("# {name} rules\n"),
    )
    .unwrap();
    files::write_json(
        &path.join("project.json"),
        &json!({"schemaVersion": 3, "name": name, "repositories": repositories,
            "guidelines": {"repository": "../ChildKit", "ref": "main"}, "agents": ["codex"]}),
    )
    .unwrap();
    commit(&path, "Fixture");
    path
}

#[test]
fn diamonds_shared_repositories_and_folder_collisions_resolve_stably() {
    let (f, _) = tree_fixture();
    // Both referenced projects reference Grand, and both declare a library in folder Lib
    // from different sources.
    let grand = project_source(&f, "Grand-spec", "Grand", json!([]));
    skill_source(&grand.join("spec/skills"), "grand-skill", "Grand.");
    commit(&grand, "Skill");
    let lib2 = f.source.join("Lib2");
    repo(&lib2);
    fs::write(lib2.join("README.md"), "# Lib 2\n").unwrap();
    commit(&lib2, "Fixture");
    project_source(
        &f,
        "Other-spec",
        "Other",
        json!([
            {"name": "lib", "url": "../Lib2", "path": "Lib"},
            {"name": "grand", "type": "project", "url": "../Grand-spec", "path": "Grand-spec"},
            {"name": "spec-guidance", "type": "guidelines", "url": "../Sample-spec", "ref": "main"}
        ]),
    );
    let child = f.source.join("Child-spec");
    let mut manifest: Value = files::read_json(&child.join("project.json")).unwrap();
    manifest["schemaVersion"] = json!(3);
    manifest["repositories"].as_array_mut().unwrap().push(
        json!({"name": "grand", "type": "project", "url": "../Grand-spec", "path": "Grand-spec"}),
    );
    files::write_json(&child.join("project.json"), &manifest).unwrap();
    commit(&child, "Reference Grand");
    let mut value = tree_manifest();
    value["repositories"].as_array_mut().unwrap().push(
        json!({"name": "other", "type": "project", "url": "../Other-spec", "path": "Other-spec"}),
    );
    files::write_json(&f.spec.join("project.json"), &value).unwrap();
    commit(&f.spec, "Reference Other");

    let info = f.clone();
    let root = info.project_root.clone();
    assert!(info.tree.warnings.is_empty(), "{:?}", info.tree.warnings);
    let names = children(&root);
    assert!(
        names.contains(&"Lib".into()) && names.contains(&"Other-spec-Lib".into()),
        "{names:?}"
    );
    // Grand is reached twice and shared guidelines several times, without false warnings.
    let inventory = skills::inventory(&info).unwrap();
    assert!(inventory.active.iter().any(|s| s.name == "grand-skill"));
    assert_eq!(
        inventory.warnings,
        [
            "Skill 'shared-name' from guidelines `kit` overrides the one from the active shared source of referenced project `Child`"
        ]
    );

    // Swapping the order of the references keeps every folder.
    let repositories = value["repositories"].as_array_mut().unwrap();
    let other = repositories.pop().unwrap();
    repositories.insert(2, other);
    files::write_json(&info.spec.join("project.json"), &value).unwrap();
    let info = workspace::info(&root, false, &|_| {}).unwrap();
    assert!(info.tree.warnings.is_empty(), "{:?}", info.tree.warnings);
    agents::sync(&info).unwrap();
    assert!(root.join("Other-spec-Lib/AGENTS.md").is_file());

    // Discovery finds the workspace from every folder, including a prefixed one.
    for folder in ["", "infra", "Other-spec", "Grand-spec", "Other-spec-Lib"] {
        assert_eq!(
            fs::canonicalize(workspace::find_spec(&root.join(folder)).unwrap()).unwrap(),
            fs::canonicalize(&info.spec).unwrap(),
            "{folder}"
        );
    }
    assert!(operations::diagnose(&root).iter().all(|c| c.ok));
}

#[test]
fn a_cycle_behind_a_shorter_path_is_rejected() {
    let (f, _) = tree_fixture();
    project_source(
        &f,
        "Other-spec",
        "Other",
        json!([{"name": "child", "type": "project", "url": "../Child-spec", "path": "Child-spec"}]),
    );
    let child = f.source.join("Child-spec");
    let mut manifest: Value = files::read_json(&child.join("project.json")).unwrap();
    manifest["schemaVersion"] = json!(3);
    manifest["repositories"].as_array_mut().unwrap().push(
        json!({"name": "other", "type": "project", "url": "../Other-spec", "path": "Other-spec"}),
    );
    files::write_json(&child.join("project.json"), &manifest).unwrap();
    commit(&child, "Reference Other");
    let mut value = tree_manifest();
    value["repositories"].as_array_mut().unwrap().push(
        json!({"name": "other", "type": "project", "url": "../Other-spec", "path": "Other-spec"}),
    );
    files::write_json(&f.spec.join("project.json"), &value).unwrap();
    commit(&f.spec, "Reference Other");
    let error = workspace::clone_project(
        &f.spec.to_string_lossy(),
        None,
        None,
        &f.destination,
        &|_| {},
    )
    .err()
    .unwrap();
    let error = format!("{error:#}");
    assert!(
        error.contains("Reference cycle: Child -> Other -> Child"),
        "{error}"
    );
}
