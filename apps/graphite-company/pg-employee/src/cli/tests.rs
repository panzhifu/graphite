use std::fs;
use std::path::PathBuf;
use std::sync::Barrier;

use graphite_company_model::{EmployeeId, EmploymentStatus};

use super::*;
use crate::directory::compat::DirectoryCompany;
use crate::directory::{EmployeeDirectory, EmployeeEdit};
use crate::sample_recipe;

fn setup() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let directory = EmployeeDirectory::open_at(&config).unwrap();
    let id = EmployeeId::parse("GH-9999").unwrap();
    directory
        .add_employee(
            &id,
            EmploymentStatus::Trial,
            None,
            &EmployeeEdit {
                name: "测试".into(),
                direction: String::new(),
                acting: None,
                manager_id: None,
                role_ids: Vec::new(),
                skills: Vec::new(),
            },
        )
        .unwrap();
    fs::write(root.path().join("设计.json"), sample_recipe()).unwrap();
    (root, config)
}

fn run(command: &str, input: &Path, dest: &Path, rest: &[&str]) -> Result<(), String> {
    avatar_cli(
        [OsString::from(command), input.into(), dest.into()]
            .into_iter()
            .chain(rest.iter().map(OsString::from)),
    )
}

#[test]
fn preview_create_and_readback_share_pixels_without_replacing_assets() {
    let (dir, config) = setup();
    let root = dir.path();
    let source = root.join("设计.json");
    let png = root.join("预览.png");
    run("preview", &source, &png, &["-24"]).unwrap();
    run("create", &source, &config, &[]).unwrap();
    let id = EmployeeId::parse("GH-9999").unwrap();
    let directory = EmployeeDirectory::open_at(&config).unwrap();
    let original = directory.avatar_bytes(&id).unwrap();
    let company = DirectoryCompany::open_at(&config).unwrap();
    let employees = company.employees().unwrap();
    let model = employees[0].model.as_ref().unwrap();
    assert_eq!(model.title(), "云朵");
    let pixels = image::open(&png).unwrap().into_rgba8();
    assert_eq!(pixels.dimensions(), (SIDE, SIDE));
    assert!(pixels.pixels().any(|p| p[3] == 255));
    assert!(pixels.pixels().any(|p| p[3] == 0));
    let glb = root.join("GH-9999.glb");
    fs::write(&glb, &original).unwrap();
    let rendered = root.join("回读.png");
    run("render", &glb, &rendered, &["-24"]).unwrap();
    let before = fs::read(&png).unwrap();
    assert_eq!(before, fs::read(&rendered).unwrap());
    fs::write(&source, sample_recipe().replace("云朵", "新名称")).unwrap();
    for (cmd, input, dest) in [
        ("create", source.as_path(), config.as_path()),
        ("preview", source.as_path(), png.as_path()),
        ("render", glb.as_path(), png.as_path()),
    ] {
        assert!(run(cmd, input, dest, &[]).is_err());
    }
    assert_eq!(before, fs::read(&png).unwrap());
    assert_eq!(original, directory.avatar_bytes(&id).unwrap());
    run("replace", &source, &config, &[]).unwrap();
    let replaced = directory.avatar_bytes(&id).unwrap();
    assert_ne!(original, replaced);
    assert_eq!(
        Model::from_glb(&replaced, "GH-9999").unwrap().title(),
        "新名称"
    );
}

#[test]
fn invalid_arguments_and_unappointed_id_leave_no_output() {
    let (dir, config) = setup();
    let root = dir.path();
    let source = root.join("设计.json");
    let png = root.join("error.png");
    for angle in ["NaN", "inf", "abc"] {
        assert!(run("preview", &source, &png, &[angle]).is_err());
    }
    assert!(run("preview", &source, &root.join("wrong.glb"), &[]).is_err());
    assert!(run("create", &source, &config, &["0"]).is_err());
    assert!(run("create", &source, Path::new("//remote/dir"), &[]).is_err());
    assert!(run("other", &source, &png, &[]).is_err());
    for id in ["../test", "GH-9998"] {
        fs::write(&source, sample_recipe().replace("GH-9999", id)).unwrap();
        assert!(run("create", &source, &config, &[]).is_err());
    }
    fs::write(&source, vec![b' '; 1024 * 1024 + 1]).unwrap();
    assert!(
        run("preview", &source, &png, &[])
            .unwrap_err()
            .contains("1048576")
    );
    assert!(!png.exists());
}

#[test]
fn concurrent_creators_publish_exactly_one_complete_file() {
    let (dir, config) = setup();
    let root = dir.path();
    let source = root.join("设计.json");
    let barrier = Barrier::new(2);
    let create = || {
        barrier.wait();
        run("create", &source, &config, &[])
    };
    std::thread::scope(|scope| {
        let one = scope.spawn(create);
        let two = scope.spawn(create);
        let first = one.join().unwrap();
        let second = two.join().unwrap();
        assert_ne!(first.is_ok(), second.is_ok());
    });
    let id = EmployeeId::parse("GH-9999").unwrap();
    let directory = EmployeeDirectory::open_at(&config).unwrap();
    let bytes = directory.avatar_bytes(&id).unwrap();
    assert!(Model::from_glb(&bytes, "GH-9999").is_ok());
}
