CREATE TABLE archived_projects (
    project TEXT PRIMARY KEY CHECK (length(trim(project)) BETWEEN 1 AND 128),
    archived_at INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

CREATE TABLE memories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    employee_id TEXT NOT NULL REFERENCES employees(id),
    project TEXT NOT NULL CHECK (length(trim(project)) BETWEEN 1 AND 128),
    module TEXT NOT NULL CHECK (length(trim(module)) BETWEEN 1 AND 128),
    summary TEXT NOT NULL CHECK (length(trim(summary)) BETWEEN 1 AND 512),
    evidence TEXT NOT NULL CHECK (length(trim(evidence)) BETWEEN 1 AND 1024),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','verified','superseded')),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    superseded_at INTEGER,
    superseded_by INTEGER REFERENCES memories(id) ON DELETE SET NULL,
    CHECK ((status = 'superseded') = (superseded_at IS NOT NULL)),
    CHECK (superseded_by IS NULL OR (status = 'superseded' AND superseded_by <> id)),
    UNIQUE (employee_id, project, module, summary, evidence)
) STRICT;

CREATE INDEX memories_recent ON memories(created_at DESC, id DESC);
CREATE INDEX memories_person ON memories(employee_id, created_at DESC, id DESC);
CREATE INDEX memories_project ON memories(project);
CREATE INDEX memories_replacement ON memories(superseded_by);
CREATE INDEX memories_recall ON memories(employee_id, project, module, created_at DESC, id DESC)
    WHERE status = 'verified';
