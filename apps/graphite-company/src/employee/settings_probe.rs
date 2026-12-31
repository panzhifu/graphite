use gpui_kit::Context;

use super::EmployeeView;

impl EmployeeView {
    pub(super) fn probe_agent_environment(&mut self, cx: &mut Context<Self>) {
        let report = crate::company_workbench::backend_probe::probe_summary(&self.config.ai);
        self.settings_error = None;
        self.settings_info = Some(report);
        cx.notify();
    }

    pub(super) fn login_agent_cli(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.settings_error = None;
        self.settings_info = Some(
            match crate::company_workbench::backend_probe::open_login_terminal(
                &self.config.ai,
                kind,
            ) {
                Ok(()) => format!("已在终端打开 {kind} 登录流程"),
                Err(error) => error,
            },
        );
        cx.notify();
    }

    pub(super) fn update_agent_cli(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.settings_error = None;
        self.settings_info = Some(
            match crate::company_workbench::backend_probe::open_update_terminal(
                &self.config.ai,
                kind,
            ) {
                Ok(()) => format!("已在终端启动 {kind} 更新"),
                Err(error) => error,
            },
        );
        cx.notify();
    }
}
