//! Push-to-talk voice shortcut for the selected employee.

use super::super::EmployeeView;
use gpui_kit::{Context, Window};
use pg_notify::{Notification, NotificationLevel, NotificationSink as _};

impl EmployeeView {
    pub(crate) fn voice_recording_active(&self, cx: &gpui_kit::App) -> bool {
        self.chat
            .voice
            .as_ref()
            .is_some_and(|voice| voice.read(cx).is_active(cx))
    }

    pub(crate) fn toggle_voice_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice_recording_active(cx) {
            if let Some(voice) = self.chat.voice.clone() {
                voice.update(cx, |voice, cx| voice.toggle(cx));
            }
            cx.notify();
            return;
        }
        let Some(index) = self.scene.focused() else {
            self.notifications.notify(
                Notification::new("语音输入", "请先点击一个员工，再开始说话")
                    .with_level(NotificationLevel::Warning),
            );
            cx.notify();
            return;
        };
        let selected_id = self.employees.get(index).map(|person| person.id.clone());
        if self.chat.target.as_ref().map(|target| target.id.clone()) != selected_id
            || !self.chat.visible
            || self.chat.voice.is_none()
        {
            self.open_chat(index, window, cx);
        }
        let Some(voice) = self.chat.voice.clone() else {
            return;
        };
        self.chat.voice_auto_send = true;
        self.stop_speech_output();
        voice.update(cx, |voice, cx| voice.toggle(cx));
        cx.notify();
    }

    pub(crate) fn cancel_voice_recording(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.voice_recording_active(cx) {
            return false;
        }
        self.chat.voice_auto_send = false;
        if let Some(voice) = self.chat.voice.clone() {
            voice.update(cx, |voice, cx| voice.cancel(cx));
        }
        cx.notify();
        true
    }
}

impl EmployeeView {
    pub(crate) fn update_chat_voice_config(
        &mut self,
        config: pg_config::VoiceConfig,
        key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(voice) = self.chat.voice.clone() {
            voice.update(cx, |voice, cx| voice.set_config(config, key, cx));
        }
    }
}
