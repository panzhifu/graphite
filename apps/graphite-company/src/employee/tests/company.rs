use super::*;
use crate::employee::store::{DirectoryStore, EmployeeStore};
use gpui_kit::{ElementId, test::TestWindowExt};
use std::{env, path::Path};

pub(super) fn isolated_config() -> PathBuf {
    let path = |key| {
        PathBuf::from(env::var_os(key).expect("explicit pilot test directory"))
            .canonicalize()
            .unwrap()
    };
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .canonicalize()
        .unwrap();
    let root = path("GRAPHITE_PILOT_TEST_ROOT");
    assert_eq!(root.parent(), Some(target.as_path()));
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("company-ui-test-")
    );
    assert_eq!(path("GRAPHITE_HOME"), root.join("home"));
    assert!(root.join("home/organization/pilot-seed.toml").is_file());
    let config = path("GRAPHITE_CONFIG_DIR");
    assert_eq!(config.parent(), Some(root.as_path()));
    assert!(
        config
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("config")
    );
    assert!(
        config.read_dir().unwrap().next().is_none(),
        "supply a fresh test config directory"
    );
    if let Some(export) = env::var_os("GRAPHITE_COMPANY_PREVIEW") {
        let export = std::path::absolute(export).unwrap();
        assert_eq!(export.file_name().unwrap(), "company-v2-preview");
        assert_eq!(export.parent().unwrap().canonicalize().unwrap(), target);
        if export.exists() {
            assert_eq!(
                export.canonicalize().unwrap(),
                target.join("company-v2-preview")
            );
        }
    }
    config
}

impl Gallery {
    fn assert_memory_evidence(&mut self, id: i64, expected: Option<&str>) {
        let drawer = self.inspect(|v| v.pilot.as_ref().unwrap().drawer().unwrap());
        self.cx.update(|cx| {
            let rows = drawer.read(cx).memory_rows();
            let row = rows.iter().find(|m| m.id == id).unwrap();
            assert!(!row.summary.is_empty());
            if let Some(proof) = expected {
                assert_eq!(row.evidence, proof);
            } else {
                assert!(rows.iter().all(|m| m.evidence.is_empty()));
            }
        });
        assert!(self.has(("memory-summary", id as usize)));
        assert_eq!(self.has(("memory-proof", id as usize)), expected.is_some());
    }

    pub(super) fn company(width: f32, height: f32, mode: ThemeMode) -> Self {
        let mut gallery = Self::build(width, height, mode, true);
        gallery.inspect(|v| {
            assert_eq!(v.error, None);
        });
        gallery
    }

    pub(super) fn has(&mut self, id: impl Into<ElementId>) -> bool {
        self.cx
            .update_window(self.window, |_, window, _| window.try_find(id).is_some())
            .unwrap()
    }

    pub(super) fn show_person(&mut self, index: usize) {
        let p = self.center(index);
        self.motion(p, false);
        assert!(!self.has("company-drawer"));
        self.down(p);
        self.up(p);
        self.finish_animation();
        assert_eq!(self.inspect(|v| v.scene.focused()), Some(index));
        assert!(self.has("company-drawer"));
        assert!(self.has("add-tag"));
    }

    pub(super) fn bring_into_view(&mut self, id: &ElementId) {
        for _ in 0..6 {
            let (y, w, h) = self
                .cx
                .update_window(self.window, |_, window, _| {
                    let target = window.find(id.clone()).bounds().center();
                    let size = window.viewport_size();
                    (target.y.as_f32(), size.width.as_f32(), size.height.as_f32())
                })
                .unwrap();
            if (145. ..h - 14.).contains(&y)
                || [
                    "close-drawer",
                    "edit-staff",
                    "open-organization",
                    "org-refresh",
                    "org-close",
                ]
                .iter()
                .any(|s| *id == ElementId::from(*s))
            {
                return;
            }
            self.send(PlatformInput::Scroll(ScrollEvent {
                position: point(px(w - 32.), px(h - 60.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(h * 0.55 - y))),
                ..Default::default()
            }));
        }
        panic!("unable to scroll to {id:?}");
    }

    pub(super) fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.bring_into_view(&id);
        self.cx
            .update_window(self.window, |_, window, cx| window.click(id, cx))
            .unwrap();
        self.draw();
    }

    pub(super) fn type_into(&mut self, id: &'static str, value: &str) {
        self.click(id);
        self.cx
            .update_window(self.window, |_, window, cx| window.input(value, cx))
            .unwrap();
        self.draw();
    }

    pub(super) fn key(&mut self, key: &str) {
        self.cx
            .update_window(self.window, |_, window, cx| window.press(key, cx))
            .unwrap();
        self.draw();
    }

    fn enter_memory(&mut self, summary: &str, evidence: &str) {
        self.click("add-memory");
        self.type_into("project", "Graphite");
        self.type_into("module", "员工画布");
        self.type_into("summary", summary);
        self.type_into("evidence", evidence);
        self.shoot("memory-form");
        self.click("save-memory");
        assert!(!self.has("save-memory"));
    }

    // No executor drain between the save and the second click. The first
    // write must complete, but only the second employee's drawer may update.
    fn save_and_switch(&mut self, index: usize) {
        self.bring_into_view(&ElementId::from("save-tag"));
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.click("save-tag", cx);
                window.click("close-drawer", cx);
                self.view.update(cx, |v, cx| {
                    v.scene.tick(Instant::now() + Duration::from_secs(1));
                    cx.notify();
                });
                window.draw(cx).clear(cx);
                let v = self.view.read(cx);
                assert!(v.pilot.as_ref().unwrap().drawer().is_none());
                let s = v
                    .scene
                    .spots()
                    .into_iter()
                    .find(|s| s.index == index)
                    .unwrap();
                let position = point(px(s.x + RAIL), px(s.y + BAR));
                assert_eq!(v.hit(s.x, s.y), Some(index));
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        click_count: 1,
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        click_count: 1,
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
            })
            .unwrap();
        self.finish_animation();
        assert_eq!(self.inspect(|v| v.scene.focused()), Some(index));
        assert!(self.has("add-tag"));
    }
}

#[test]
#[ignore = "writes only to a fresh target/company-ui-test-* copy with explicit Home and config"]
fn headless_company_pilot() {
    let config = isolated_config();
    let mut ui = Gallery::company(1280., 800., ThemeMode::Light);
    let db = DirectoryStore::open().unwrap();
    assert!(db.path().starts_with(config.join("agent-company")));
    assert!(!config.join("graphite.db").exists());
    assert!(
        db.profiles()
            .unwrap()
            .iter()
            .all(|p| p.department.is_none() && p.status == "试用")
    );
    assert_eq!(db.departments().unwrap().len(), 4);
    ui.shoot("overview");
    ui.show_person(0);
    ui.shoot("profile");
    let center = ui.center(0);
    ui.down(center);
    let turned = center + point(px(66.), px(0.));
    ui.motion(turned, true);
    ui.up(turned);
    assert!(ui.inspect(|v| v.scene.yaw(0).abs() > 0.5));
    assert!(ui.has("company-drawer"));
    ui.shoot("rotated");
    ui.click("change-dept");
    ui.shoot("departments");
    ui.click((
        "department",
        db.organization().unwrap().departments[0].id as usize,
    ));
    let person = &db.profiles().unwrap()[0];
    assert_eq!(
        person.department.as_ref(),
        db.departments().unwrap().first()
    );
    assert_eq!(person.status, "试用");
    ui.click("change-dept");
    ui.click("clear-dept");
    assert!(db.profiles().unwrap()[0].department.is_none());
    ui.click("add-tag");
    ui.click("verified");
    ui.click("save-tag");
    assert!(ui.has("tag-evidence"));
    assert!(
        db.profiles().unwrap()[0]
            .tags
            .iter()
            .all(|t| t.kind != "verified")
    );
    ui.click("identity");
    ui.type_into("tag-name", "试用员工");
    ui.type_into("tag-description", "当前任命处于试用期");
    ui.shoot("tag-form");
    ui.save_and_switch(1);
    let profile = &db.profiles().unwrap()[0];
    let tag = profile.tags.iter().find(|t| t.name == "试用员工").unwrap();
    let tag_id = tag.id as usize;
    assert!(!ui.has(("unlink", tag_id)));
    ui.click("add-tag");
    ui.click(("reuse-tag", tag_id));
    ui.click("identity");
    ui.shoot("shared-tag");
    ui.click("save-tag");
    assert!(
        db.profiles().unwrap()[1]
            .tags
            .iter()
            .any(|t| t.id == tag.id)
    );
    ui.click(("unlink", tag_id));
    assert!(
        db.profiles().unwrap()[1]
            .tags
            .iter()
            .all(|t| t.id != tag.id)
    );
    assert!(
        db.profiles().unwrap()[0]
            .tags
            .iter()
            .any(|t| t.id == tag.id)
    );

    let mine = Some("GH-0002");
    ui.click("add-tag");
    ui.click(("reuse-tag", tag_id));
    ui.click("identity");
    ui.click("save-tag");
    ui.enter_memory("拖动形象可以旋转", "员工画布交互测试");
    let first = &db.find_memories(mine, "旋", 10).unwrap()[0];
    assert_eq!(first.status, "pending");
    ui.type_into("memory-query", "旋");
    ui.key("enter");
    assert!(ui.has("clear-search"));
    ui.shoot("memory-search");
    ui.assert_memory_evidence(first.id, Some(&first.evidence));
    ui.click("scope-all");
    ui.assert_memory_evidence(first.id, None);
    assert!(!ui.has(("verify", first.id as usize)));
    ui.click("scope-mine");
    ui.assert_memory_evidence(first.id, Some(&first.evidence));
    ui.click(("verify", first.id as usize));
    assert_eq!(
        db.recall("GH-0002", "Graphite", "员工画布", "旋", 10)
            .unwrap()
            .len(),
        1
    );
    ui.enter_memory("按住形象横向拖动可以旋转", "员工画布无头交互测试");
    let second = &db.find_memories(mine, "横向", 10).unwrap()[0];
    ui.click(("verify", second.id as usize));

    // The newest items in the same scope address unrelated topics.
    let unrelated = [
        ("点击空白处返回原视图", "employee_scene 的复位测试"),
        ("形象以工号匹配 GLB", "形象加载契约"),
        ("左栏员工可找回画布外的形象", "总览还原测试"),
    ]
    .map(|(summary, evidence)| {
        let id = db
            .remember("GH-0002", "Graphite", "员工画布", summary, evidence)
            .unwrap();
        db.verify_memory("GH-0002", id).unwrap();
        id
    });
    let other = db
        .remember(
            "GH-0003",
            "Graphite",
            "员工画布",
            "形象使用透明背景",
            "模型渲染测试",
        )
        .unwrap();
    db.verify_memory("GH-0003", other).unwrap();
    let elsewhere = db
        .remember(
            "GH-0002",
            "Graphite",
            "窗口栏",
            "右侧保留窗口按钮",
            "窗口栏实现",
        )
        .unwrap();
    db.verify_memory("GH-0002", elsewhere).unwrap();
    ui.type_into("memory-query", &format!("#{}", first.id));
    ui.click("search-memory");
    assert!(!ui.has(("forget", second.id as usize)));
    ui.click(("replace", first.id as usize));
    assert!(!ui.has("confirm-memory"));
    for id in unrelated {
        assert!(ui.has(("choose-replacement", id as usize)));
    }
    assert!(!ui.has(("choose-replacement", other as usize)));
    assert!(!ui.has(("choose-replacement", elsewhere as usize)));
    assert!(!ui.has(("choose-replacement", first.id as usize)));
    ui.bring_into_view(&("choose-replacement", unrelated[0] as usize).into());
    ui.shoot("choose-replacement");
    ui.click(("choose-replacement", unrelated[1] as usize));
    ui.click("choose-again");
    assert!(!ui.has("confirm-memory"));
    ui.click(("choose-replacement", second.id as usize));
    ui.bring_into_view(&"confirm-memory".into());
    ui.shoot("confirm-replacement");
    ui.click("confirm-memory");
    let old = db
        .find_memories(mine, "旋", 10)
        .unwrap()
        .into_iter()
        .find(|m| m.id == first.id)
        .unwrap();
    assert_eq!(old.status, "superseded");
    assert_eq!(old.superseded_by, Some(second.id));
    assert!(!ui.has(("verify", first.id as usize)));
    assert!(!ui.has(("replace", first.id as usize)));
    let valid = db
        .recall("GH-0002", "Graphite", "员工画布", "", 50)
        .unwrap();
    assert!(unrelated.iter().all(|id| valid.iter().any(|m| m.id == *id)));
    ui.click("clear-search");
    ui.type_into("memory-query", "旋");
    ui.click("scope-all");
    ui.assert_memory_evidence(second.id, None);
    assert!(!ui.has(("replace", second.id as usize)));
    ui.click("scope-mine");
    ui.assert_memory_evidence(second.id, Some(&second.evidence));
    ui.bring_into_view(&("forget", first.id as usize).into());
    ui.shoot("superseded");
    ui.click(("archive", second.id as usize));
    ui.bring_into_view(&"confirm-memory".into());
    ui.shoot("confirm-archive");
    ui.click("confirm-memory");
    ui.shoot("archived");
    assert!(db.find_memories(Some("GH-0003"), "", 10).unwrap()[0].archived);
    assert!(
        db.find_memories(mine, "旋", 10)
            .unwrap()
            .iter()
            .all(|m| m.archived)
    );
    ui.click(("restore", second.id as usize));
    ui.click("confirm-memory");
    assert!(!db.find_memories(Some("GH-0003"), "", 10).unwrap()[0].archived);
    assert!(
        db.find_memories(mine, "旋", 10)
            .unwrap()
            .iter()
            .all(|m| !m.archived)
    );
    ui.click(("forget", first.id as usize));
    assert_eq!(db.find_memories(mine, "旋", 10).unwrap().len(), 2);
    ui.shoot("confirm-delete");
    ui.click("cancel-form");
    assert_eq!(db.find_memories(mine, "旋", 10).unwrap().len(), 2);
    ui.click(("forget", first.id as usize));
    ui.click("confirm-memory");
    assert_eq!(db.find_memories(mine, "旋", 10).unwrap().len(), 1);
    ui.click("memory-query");
    ui.key("escape");
    ui.finish_animation();
    assert!(!ui.has("company-drawer"));
    assert_eq!(ui.inspect(|v| v.scene.focused()), None);
    ui.show_person(1);
    assert!(ui.has(("unlink", tag_id)));
    assert!(ui.has(("forget", second.id as usize)));
    assert!(!ui.has(("forget", first.id as usize)));
    ui.type_into("memory-query", "横向");
    ui.click("search-memory");
    ui.bring_into_view(&("forget", second.id as usize).into());
    ui.shoot("reopened");
    ui.click("clear-search");
    ui.type_into("memory-query", "#9999999999999999999999999");
    ui.click("search-memory");
    assert!(ui.has(("unlink", tag_id)));
    assert!(!ui.has(("forget", second.id as usize)));
    ui.click("clear-search");
    assert!(ui.has(("forget", second.id as usize)));
    drop(ui);

    let mut compact = Gallery::company(860., 540., ThemeMode::Dark);
    compact.show_person(0);
    assert!(compact.has(("unlink", tag_id)));
    compact.shoot("small-dark");
    compact.type_into("memory-query", "旋");
    compact.click("search-memory");
    assert!(!compact.has(("forget", second.id as usize)));
    compact.click("scope-all");
    compact.assert_memory_evidence(second.id, None);
    assert!(!compact.has(("forget", second.id as usize)));
    compact.send(PlatformInput::Scroll(ScrollEvent {
        position: point(px(816.), px(440.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-96.))),
        ..Default::default()
    }));
    compact.shoot("all-staff");
    compact.click("clear-search");
    compact.type_into("memory-query", "无头");
    compact.click("search-memory");
    compact.assert_memory_evidence(second.id, None);
    compact.click("close-drawer");
    compact.finish_animation();
    compact.show_person(1);
    compact.assert_memory_evidence(second.id, Some(&second.evidence));
    assert!(compact.has(("forget", second.id as usize)));
    assert!(compact.has(("unlink", tag_id)));
    assert!(!compact.has("clear-search"));
    compact.click("add-memory");
    compact.type_into("summary", "未保存");
    compact.key("escape");
    assert!(compact.has("company-drawer"));
    assert!(!compact.has("summary"));
    compact.click("close-drawer");
    compact.finish_animation();
    assert_eq!(db.find_memories(None, "未保存", 10).unwrap().len(), 0);
    compact.show_person(2);
    assert!(!compact.has(("forget", second.id as usize)));
    compact.shoot("small-third");
    let blank = point(px(RAIL + 16.), px(BAR + 18.));
    compact.down(blank);
    compact.up(blank);
    compact.finish_animation();
    assert!(!compact.has("company-drawer"));
    drop(compact);

    let mut original = Gallery::new(1280., 800., ThemeMode::Light);
    assert!(original.inspect(|v| v.pilot.is_none()));
    let at = original.center(1);
    original.motion(at, false);
    assert_eq!(original.inspect(|v| v.scene.hover()), Some(1));
    original.down(at);
    original.up(at);
    original.finish_animation();
    assert!(!original.has("company-drawer"));
    assert_eq!(original.inspect(|v| v.scene.hover()), None);
    assert!(!config.join("graphite.db").exists());
}
