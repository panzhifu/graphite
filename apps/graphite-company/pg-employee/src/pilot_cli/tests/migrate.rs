use super::*;

#[test]
fn help_and_bad_arguments_do_not_open_any_database() {
    let unopened =
        || -> Result<DirectoryCompany, String> { panic!("纯参数命令打开了数据库") };
    let help = dispatch(&["--help"], unopened).unwrap();
    let text = help.format(false).unwrap();
    assert!(!text.contains("migrate-nodes"));
    assert!(text.contains("不自动导入 v2"));
    for args in [
        &["migrate-nodes"][..],
        &["migrate-nodes", "--v2-db", "legacy.db"],
        &["migrate-nodes", "extra"][..],
        &["migrate-nodes", "--v2-db"],
        &["migrate-nodes", "--v2-db", "--json"],
        &["migrate-nodes", "--unknown"],
    ] {
        assert!(dispatch(args, unopened).is_err(), "{args:?}");
    }
}
