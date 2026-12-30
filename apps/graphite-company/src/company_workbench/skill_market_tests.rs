use super::*;
use std::process::Command;

#[test]
fn local_source_search_and_source_config_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let skills_root = dir.path().join("market");
    let skill_dir = skills_root.join("demo");
    fs::create_dir_all(skill_dir.join("references")).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: 演示技能\nversion: 1.0.0\n---\n\n# 演示技能\n\n正文",
    )
    .unwrap();
    fs::write(skill_dir.join("references/a.md"), "ref").unwrap();
    add_source(
        &config,
        SkillSource::Local {
            id: "local-dev".into(),
            path: skills_root.to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    let result = search_market(&config, Some("演示"), None).unwrap();
    assert_eq!(result.skills.len(), 1);
    assert_eq!(result.skills[0].skill_id, "demo-skill");
    assert!(!result.skills[0].installed);
    let outcome = install_from_source(&config, "local-dev", "demo-skill", None).unwrap();
    assert_eq!(outcome.resource_count, 1);
    let result = search_market(&config, None, Some("local-dev")).unwrap();
    assert!(result.skills[0].installed);
    let update = update_skill(&config, "demo-skill", false).unwrap();
    assert!(update.up_to_date);
    let sources = remove_source(&config, "local-dev").unwrap();
    assert!(sources.is_empty());
}

#[test]
fn registry_cache_search_uses_index_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    add_source(
        &config,
        SkillSource::Registry {
            id: "registry-dev".into(),
            url: "https://example.invalid/index.json".into(),
        },
    )
    .unwrap();
    let path = registry_cache_path(&config, "registry-dev");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        serde_json::to_string(&RegistryIndex {
            schema_version: 1,
            skills: vec![RegistryEntry {
                name: "remote-skill".into(),
                title: "远程技能".into(),
                description: "来自 Registry".into(),
                version: "2.0.0".into(),
                repository: "owner/repo".into(),
                branch: "main".into(),
                path: "skills/remote-skill".into(),
                checksum: "abc".into(),
            }],
        })
        .unwrap(),
    )
    .unwrap();
    let result = search_market(&config, Some("远程"), Some("registry-dev")).unwrap();
    assert_eq!(result.skills.len(), 1);
    assert_eq!(result.skills[0].skill_id, "remote-skill");
    assert_eq!(result.skills[0].version, "2.0.0");
    assert_eq!(result.skills[0].checksum, "abc");
    assert_eq!(result.skills[0].source_kind, "registry");
}

#[test]
fn github_source_syncs_and_installs_from_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let repo = dir.path().join("repo");
    let package = repo.join("skills/demo");
    fs::create_dir_all(package.join("references")).unwrap();
    fs::write(
        package.join("SKILL.md"),
        "---\nname: git-skill\ndescription: GitHub 技能\n---\n\n# GitHub 技能\n\n正文",
    )
    .unwrap();
    fs::write(package.join("references/a.md"), "github ref").unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
    add_source(
        &config,
        SkillSource::GitHub {
            id: "github-dev".into(),
            repo: repo.to_string_lossy().into_owned(),
            branch: String::new(),
            path: String::new(),
        },
    )
    .unwrap();
    let pending = search_market(&config, None, Some("github-dev")).unwrap();
    assert_eq!(pending.pending_sources, vec!["github-dev".to_owned()]);
    let reports = sync_source(&config, Some("github-dev")).unwrap();
    assert_eq!(reports[0].skill_count, 1);
    let found = search_market(&config, Some("GitHub"), Some("github-dev")).unwrap();
    assert_eq!(found.skills.len(), 1);
    assert_eq!(found.skills[0].skill_id, "git-skill");
    let outcome = install_from_source(&config, "github-dev", "git-skill", None).unwrap();
    assert_eq!(outcome.resource_count, 1);
    assert_eq!(outcome.skill_id, "git-skill");
}

#[test]
fn update_refuses_locally_modified_skill_unless_forced() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let skills_root = dir.path().join("market");
    let skill_dir = skills_root.join("demo");
    fs::create_dir_all(skill_dir.join("examples")).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: 演示技能\nversion: 1.0.0\n---\n\n# 演示技能\n\n原文",
    )
    .unwrap();
    fs::write(skill_dir.join("examples/a.md"), "example").unwrap();
    add_source(
        &config,
        SkillSource::Local {
            id: "local-dev".into(),
            path: skills_root.to_string_lossy().into_owned(),
        },
    )
    .unwrap();
    let outcome = install_from_source(&config, "local-dev", "demo-skill", None).unwrap();
    assert_eq!(outcome.resource_count, 1);
    skill_store::edit_skill_content(
        &config,
        "demo-skill",
        skill_store::SkillContentPatch {
            title: Some("中文技能".into()),
            description: Some("中文化".into()),
            markdown: Some("# 中文技能\n\n本地译文".into()),
        },
        None,
    )
    .unwrap();
    let edited = skill_store::read_skill(&config, "demo-skill")
        .unwrap()
        .unwrap();
    assert!(edited.skill.as_ref().unwrap().locally_modified);

    let refused = update_skill(&config, "demo-skill", false).unwrap_err();
    assert!(refused.contains("本地修改"), "{refused}");
    let forced = update_skill(&config, "demo-skill", true).unwrap();
    assert!(!forced.up_to_date);
    let restored = skill_store::read_skill(&config, "demo-skill")
        .unwrap()
        .unwrap();
    let skill = restored.skill.as_ref().unwrap();
    assert!(!skill.locally_modified);
    assert_eq!(restored.title, "演示技能");
    assert!(restored.markdown.contains("原文"));
    let resource = skill_store::read_skill(&config, "demo-skill")
        .unwrap()
        .unwrap();
    assert_eq!(resource.skill.as_ref().unwrap().resources.len(), 1);
}

#[test]
fn source_identity_is_normalized() {
    let github = SkillSource::GitHub {
        id: "gh".into(),
        repo: " owner/repo.git ".into(),
        branch: " main ".into(),
        path: " /skills ".into(),
    };
    assert_eq!(github.identity(), "github:owner/repo@main:skills");
    let registry = SkillSource::Registry {
        id: "reg".into(),
        url: " https://example.test/index.json/ ".into(),
    };
    assert_eq!(
        registry.identity(),
        "registry:https://example.test/index.json"
    );
}
