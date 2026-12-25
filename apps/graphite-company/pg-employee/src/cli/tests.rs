use std::sync::Barrier;

use super::*;
use crate::sample_recipe;

const TEAM: &str = r#"
[[roles]]
id = "art"
department = "测试"
title = "设计"
[[employees]]
id = "GH-9999"
name = "测试"
skills = []
[[appointments]]
employee_id = "GH-9999"
role = "art"
reports_to = "King"
status = "trial"
start_date = 2020-01-01
"#;

fn setup() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    fs::create_dir(home.join("organization")).unwrap();
    fs::write(home.join("organization/team.toml"), TEAM).unwrap();
    fs::write(home.join("设计.json"), sample_recipe()).unwrap();
    root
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
    let dir = setup();
    let home = dir.path();
    let source = home.join("设计.json");
    let png = home.join("预览.png");
    let asset = home.join("organization/avatars/GH-9999.glb");
    run("preview", &source, &png, &["-24"]).unwrap();
    assert!(!asset.exists());
    run("create", &source, home, &[]).unwrap();
    let original = fs::read(&asset).unwrap();
    let roster = roster::load_from(home).unwrap();
    let model = roster[0].model.as_ref().unwrap();
    assert_eq!(model.title(), "云朵");
    let pixels = image::open(&png).unwrap().into_rgba8();
    assert_eq!(pixels.dimensions(), (SIDE, SIDE));
    assert!(pixels.pixels().any(|p| p[3] == 255));
    assert!(pixels.pixels().any(|p| p[3] == 0));
    let rendered = home.join("回读.png");
    run("render", &asset, &rendered, &["-24"]).unwrap();
    let before = fs::read(&png).unwrap();
    assert_eq!(before, fs::read(&rendered).unwrap());
    fs::write(&source, sample_recipe().replace("云朵", "新名称")).unwrap();
    for (cmd, input, dest) in [
        ("create", &source, home),
        ("preview", &source, png.as_path()),
        ("render", &asset, png.as_path()),
    ] {
        assert!(run(cmd, input, dest, &[]).is_err());
    }
    assert_eq!(before, fs::read(&png).unwrap());
    assert_eq!(original, fs::read(&asset).unwrap());
}

#[test]
fn invalid_arguments_and_unappointed_id_leave_no_output() {
    let dir = setup();
    let home = dir.path();
    let source = home.join("设计.json");
    let png = home.join("error.png");
    for angle in ["NaN", "inf", "abc"] {
        assert!(run("preview", &source, &png, &[angle]).is_err());
    }
    assert!(run("preview", &source, &home.join("wrong.glb"), &[]).is_err());
    assert!(run("create", &source, home, &["0"]).is_err());
    assert!(run("create", &source, Path::new("//remote/dir"), &[]).is_err());
    assert!(run("other", &source, &png, &[]).is_err());
    for id in ["../test", "GH-9998"] {
        fs::write(&source, sample_recipe().replace("GH-9999", id)).unwrap();
        assert!(run("create", &source, home, &[]).is_err());
    }
    fs::write(&source, vec![b' '; 1024 * 1024 + 1]).unwrap();
    assert!(
        run("preview", &source, &png, &[])
            .unwrap_err()
            .contains("1048576")
    );
    assert!(!home.join("organization/avatars").exists());
    assert!(!png.exists());
}

#[test]
fn concurrent_creators_publish_exactly_one_complete_file() {
    let dir = setup();
    let home = dir.path();
    let source = home.join("设计.json");
    let barrier = Barrier::new(2);
    let create = || {
        barrier.wait();
        run("create", &source, home, &[])
    };
    std::thread::scope(|scope| {
        let one = scope.spawn(create);
        let two = scope.spawn(create);
        assert_ne!(one.join().unwrap().is_ok(), two.join().unwrap().is_ok());
    });
    let folder = home.join("organization/avatars");
    assert_eq!(folder.read_dir().unwrap().count(), 1);
    let bytes = fs::read(folder.join("GH-9999.glb")).unwrap();
    assert!(Model::from_glb(&bytes, "GH-9999").is_ok());
}

#[cfg(unix)]
#[test]
fn refuse_redirected_avatar_directory() {
    let dir = setup();
    let home = dir.path();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), home.join("organization/avatars")).unwrap();
    assert!(run("create", &home.join("设计.json"), home, &[]).is_err());
    assert_eq!(outside.path().read_dir().unwrap().count(), 0);
}
