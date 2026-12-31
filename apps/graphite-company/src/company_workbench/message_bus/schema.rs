//! Message bus table schema.

pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id INTEGER NOT NULL DEFAULT 0,
    reply_to_id INTEGER,
    sender_employee_id TEXT NOT NULL,
    body TEXT NOT NULL,
    task_id TEXT,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS company_message_deliveries (
    message_id INTEGER NOT NULL,
    recipient_employee_id TEXT NOT NULL,
    status TEXT NOT NULL,
    error TEXT,
    created_at INTEGER NOT NULL,
    delivered_at INTEGER,
    completed_at INTEGER,
    priority INTEGER NOT NULL DEFAULT 0,
    read_at INTEGER,
    PRIMARY KEY (message_id, recipient_employee_id)
);
CREATE TABLE IF NOT EXISTS company_employee_auto_turns (
    employee_id TEXT PRIMARY KEY,
    turns INTEGER NOT NULL DEFAULT 0,
    tokens INTEGER NOT NULL DEFAULT 0,
    wall_ms INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_company_message_deliveries_recipient
    ON company_message_deliveries(recipient_employee_id, status);
CREATE INDEX IF NOT EXISTS idx_company_messages_thread
    ON company_messages(thread_id, id);
"#;
