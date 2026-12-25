use super::{Gallery, ThemeMode, company::isolated_config};
use gpui_kit::test::TestWindowExt;
use pg_employee::directory::compat::StaffEdit;

use crate::employee::store::{DirectoryStore, EmployeeStore};

fn staff(db: &DirectoryStore, id: &str) -> StaffEdit {
    db.organization()
        .unwrap()
        .staff
        .into_iter()
        .find(|s| s.employee_id == id)
        .unwrap()
        .edit
}

impl Gallery {
    fn expect_org_conflict(&mut self, shot: &str) {
        for _ in 0..2 {
            self.click("org-save");
            assert!(self.has("org-save"));
            let panel = self.inspect(|v| v.panel.clone().unwrap());
            self.cx.update(|cx| {
                assert_eq!(panel.read(cx).error(), Some("组织资料已更新，请刷新再试"))
            });
        }
        self.shoot(shot);
        self.click("org-cancel");
        self.click("org-refresh");
    }

    fn replace_text(&mut self, id: &'static str, text: &str) {
        self.click(id);
        self.key("ctrl-a");
        self.cx
            .update_window(self.window, |_, w, cx| w.input(text, cx))
            .unwrap();
        self.draw();
    }

    fn person_by_id(&mut self, id: &str) {
        let index = self.inspect(|v| v.employees.iter().position(|p| p.id == id).unwrap());
        self.show_person(index);
    }

    fn close_profile(&mut self) {
        self.click("close-drawer");
        self.finish_animation();
        assert!(!self.has("company-drawer"));
    }

    fn register(&mut self, name: &str, db: &DirectoryStore) -> String {
        let previous = db.organization().unwrap().staff;
        self.click("org-add-trial");
        self.type_into("org-name", name);
        self.click("org-save");
        let new = db
            .organization()
            .unwrap()
            .staff
            .into_iter()
            .find(|p| !previous.iter().any(|s| s.employee_id == p.employee_id))
            .unwrap();
        assert_eq!(new.edit.name, name);
        assert!(
            new.edit.direction.is_empty()
                && new.edit.manager_id.is_none()
                && new.edit.role_ids.is_empty()
        );
        let profile = db
            .profiles()
            .unwrap()
            .into_iter()
            .find(|p| p.employee_id == new.employee_id)
            .unwrap();
        assert!(profile.department.is_none());
        assert_eq!(profile.status, "试用");
        assert!(self.inspect(|v| {
            v.employees
                .iter()
                .any(|p| p.id == new.employee_id && p.model.is_none())
        }));
        new.employee_id
    }
}

#[test]
#[ignore = "requires an isolated v2 Home and empty configuration directory under target"]
fn headless_organization() {
    let config = isolated_config();
    let mut ui = Gallery::company(1280., 800., ThemeMode::Light);
    let db = DirectoryStore::open().unwrap();
    assert!(db.path().starts_with(config.join("agent-company")));
    let initial = db.organization().unwrap();
    let manager = initial.staff[0].employee_id.clone();
    let existing = initial.roles[0].id.clone();
    ui.shoot("v2-overview");
    ui.click("open-organization");
    assert!(!ui.has("open-organization"));
    assert!(ui.has("org-close"));
    ui.shoot("organization");
    let other = DirectoryStore::open().unwrap();
    ui.click("org-root");
    ui.replace_text("org-name", "旧顶层草稿");
    other.set_root_name("外部总部").unwrap();
    ui.expect_org_conflict("concurrent-root");
    assert_eq!(db.organization().unwrap().root, "外部总部");
    ui.click("org-root");
    ui.replace_text("org-name", "试用总部");
    ui.click("org-save");
    assert_eq!(db.organization().unwrap().root, "试用总部");
    ui.click("org-add-dept");
    ui.type_into("org-name", "交互体验部");
    ui.click("org-save");
    let departments = db.organization().unwrap().departments;
    let parent = departments
        .iter()
        .find(|d| d.name == "交互体验部")
        .unwrap()
        .id;
    ui.click("org-add-dept");
    ui.type_into("org-name", "桌面组");
    ui.click(("org-parent", parent as usize));
    ui.shoot("department-form");
    ui.click("org-save");
    let departments = db.organization().unwrap().departments;
    let child = departments.iter().find(|d| d.name == "桌面组").unwrap().id;
    ui.click(("org-dept", child as usize));
    ui.replace_text("org-name", "旧部门草稿");
    other.edit_department(child, "桌面组", None).unwrap();
    ui.expect_org_conflict("concurrent-department");
    assert!(
        db.organization()
            .unwrap()
            .departments
            .iter()
            .any(|d| d.id == child && d.name == "桌面组" && d.parent_id.is_none())
    );
    ui.click(("org-dept", child as usize));
    ui.click(("org-parent", parent as usize));
    ui.replace_text("org-name", "桌面体验组");
    other.set_root_name("组织总部").unwrap();
    ui.click("org-save");
    assert_eq!(db.organization().unwrap().root, "组织总部");
    let departments = db.organization().unwrap().departments;
    assert!(
        departments
            .iter()
            .any(|d| d.name == "桌面体验组" && d.id == child && d.parent_id == Some(parent))
    );
    ui.click(("org-dept", parent as usize));
    ui.click(("org-parent", child as usize));
    ui.click("org-save");
    assert!(ui.has("org-save"));
    assert_eq!(db.organization().unwrap().departments, departments);
    ui.shoot("department-cycle");
    ui.key("escape");
    assert!(ui.has("org-add-role"));
    ui.click("org-add-role");
    ui.type_into("org-name", "体验设计");
    ui.type_into("org-extra", "interaction-design");
    ui.click(("org-parent", parent as usize));
    ui.shoot("role-form");
    ui.click("org-save");
    ui.click("org-role-interaction-design");
    ui.replace_text("org-name", "旧岗位草稿");
    other
        .edit_role("interaction-design", "体验设计", child)
        .unwrap();
    ui.expect_org_conflict("concurrent-role");
    assert!(
        db.organization()
            .unwrap()
            .roles
            .iter()
            .any(|r| r.id == "interaction-design"
                && r.title == "体验设计"
                && r.department_id == child)
    );
    ui.click("org-role-interaction-design");
    ui.replace_text("org-name", "交互设计师");
    ui.click(("org-parent", child as usize));
    ui.click("org-save");
    assert!(
        db.organization()
            .unwrap()
            .roles
            .iter()
            .any(|r| r.title == "交互设计师"
                && r.id == "interaction-design"
                && r.department_id == child)
    );
    let id = ui.register("新同事", &db);
    ui.shoot("registered");
    ui.click("org-close");
    ui.finish_animation();
    ui.shoot("four-people");
    ui.person_by_id(&id);
    ui.shoot("no-avatar");
    ui.click("edit-staff");
    ui.replace_text("staff-name", "云舟");
    ui.type_into("staff-direction", "交互设计");
    ui.type_into("staff-acting", "体验协调");
    ui.type_into("staff-skills", "gpui-development, rust-best-practices");
    ui.click(format!("manager-{manager}"));
    ui.click("staff-role-interaction-design");
    ui.click(format!("staff-role-{existing}"));
    ui.shoot("staff-form");
    ui.click("save-staff");
    let updated = staff(&db, &id);
    assert_eq!(updated.name, "云舟");
    assert_eq!(updated.manager_id.as_ref(), Some(&manager));
    assert_eq!(updated.role_ids.len(), 2);
    assert_eq!(updated.skills.len(), 2);
    assert_eq!(updated.acting.as_deref(), Some("体验协调"));
    assert!(ui.inspect(|v| v.employees.iter().any(|p| p.id == id && p.name == "云舟")));
    ui.shoot("staff-saved");
    ui.close_profile();
    ui.person_by_id(&manager);
    ui.click("edit-staff");
    ui.click(format!("manager-{id}"));
    ui.click("save-staff");
    assert!(ui.has("save-staff"));
    assert_eq!(staff(&db, &manager).manager_id, None);
    ui.shoot("staff-cycle");
    ui.click("cancel-form");
    ui.close_profile();
    ui.person_by_id(&id);
    ui.click("edit-staff");
    let cli = DirectoryStore::open().unwrap();
    let mut external = updated.clone();
    external.name = "外部更新".into();
    cli.edit_staff(&id, &external).unwrap();
    ui.replace_text("staff-name", "旧草稿");
    ui.click("save-staff");
    assert!(ui.has("save-staff"));
    assert_eq!(staff(&db, &id), external);
    ui.shoot("concurrent-staff");
    ui.click("cancel-form");
    ui.click("open-organization");
    assert!(!ui.has("company-drawer"));
    external.name = "试用同事".into();
    cli.edit_staff(&id, &external).unwrap();
    ui.click("org-refresh");
    assert!(ui.inspect(|v| {
        v.employees
            .iter()
            .any(|p| p.id == id && p.name == "试用同事")
    }));
    ui.click(format!("org-person-{id}"));
    ui.finish_animation();
    assert!(ui.has("company-drawer"));
    assert!(!ui.has("org-panel"));
    ui.close_profile();
    drop(ui);
    let mut compact = Gallery::company(860., 540., ThemeMode::Dark);
    compact.click("open-organization");
    assert!(!compact.has("open-organization"));
    assert!(compact.has("org-close"));
    compact.shoot("org-dark");
    compact.click(format!("org-person-{id}"));
    compact.finish_animation();
    compact.shoot("staff-dark");
    assert!(compact.has("edit-staff"));
    assert_eq!(staff(&db, &id), external);
}

#[test]
#[ignore = "requires an isolated v2 Home and empty configuration directory under target"]
fn headless_profile_tags() {
    let config = isolated_config();
    let mut ui = Gallery::company(1280., 800., ThemeMode::Light);
    let db = DirectoryStore::open().unwrap();
    assert!(db.path().starts_with(config.join("agent-company")));
    let org = db.organization().unwrap();
    let a = &org.staff[0].employee_id;
    let b = &org.staff[1].employee_id;
    ui.person_by_id(a);
    ui.shoot("profile-clean");
    ui.click("add-tag");
    ui.shoot("tag-picker");
    ui.click("cancel-form");
    ui.close_profile();
    let stale = db.create_tag("检索体验", "交互验证").unwrap();
    ui.person_by_id(a);
    ui.click("add-tag");
    ui.type_into("tag-filter", "验证");
    ui.click(("reuse-tag", stale as usize));
    ui.click("verified");
    ui.type_into("tag-evidence", "隔离测试凭证");
    db.edit_tag(stale, "已改名称", "说明变化").unwrap();
    ui.click("save-tag");
    assert!(ui.has("tag-name"));
    assert!(db.tag_uses(stale).unwrap().is_empty());
    ui.shoot("stale-tag");
    ui.replace_text("tag-filter", "说明变化");
    ui.click(("reuse-tag", stale as usize));
    ui.click("save-tag");
    assert!(db.tag_uses(stale).unwrap().is_empty());
    ui.click("topic");
    ui.click("save-tag");
    ui.close_profile();
    ui.person_by_id(b);
    ui.click("add-tag");
    ui.type_into("tag-filter", "已改");
    ui.click(("reuse-tag", stale as usize));
    ui.click("direction");
    ui.shoot("reuse-by-description");
    ui.click("save-tag");
    let uses = db.tag_uses(stale).unwrap();
    assert_eq!(uses.len(), 2);
    assert!(
        uses.iter()
            .any(|u| u.target.target_id == *a && u.kind == "topic")
    );
    assert!(
        uses.iter()
            .any(|u| u.target.target_id == *b && u.kind == "direction")
    );
    let memory = db
        .remember(b, "Graphite", "员工画布", "档案内复用词条", "隔离测试")
        .unwrap();
    ui.click("edit-staff");
    ui.replace_text("staff-name", "测试更名");
    ui.click("save-staff");
    assert!(ui.has(("unlink", stale as usize)));
    assert!(ui.has(("forget", memory as usize)));
    ui.shoot("profile-after-rename");
    ui.close_profile();
    ui.person_by_id(a);
    assert!(!ui.has(("forget", memory as usize)));
    ui.click(("unlink", stale as usize));
    assert_eq!(db.tag_uses(stale).unwrap().len(), 1);
    ui.close_profile();
    ui.person_by_id(b);
    assert!(ui.has(("unlink", stale as usize)));
    assert!(ui.has(("forget", memory as usize)));
}
