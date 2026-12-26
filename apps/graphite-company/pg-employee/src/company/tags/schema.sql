CREATE TABLE tags (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE,
    description TEXT NOT NULL
) STRICT;

CREATE TABLE employee_tags (
    employee_id TEXT NOT NULL REFERENCES employees(id),
    tag_id INTEGER NOT NULL REFERENCES tags(id),
    kind TEXT NOT NULL CHECK (kind IN ('identity','direction','verified','topic')),
    evidence TEXT,
    PRIMARY KEY (employee_id, tag_id),
    CHECK (kind <> 'verified' OR (evidence IS NOT NULL AND length(trim(evidence)) > 0))
) STRICT;

CREATE TABLE tag_targets (
    target_type TEXT NOT NULL CHECK (target_type IN ('project','document')),
    target_id TEXT NOT NULL,
    title TEXT NOT NULL,
    PRIMARY KEY (target_type, target_id)
) STRICT;

CREATE TABLE target_tags (
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    tag_id INTEGER NOT NULL REFERENCES tags(id),
    PRIMARY KEY (target_type, target_id, tag_id),
    FOREIGN KEY (target_type, target_id) REFERENCES tag_targets(target_type, target_id)
) STRICT;

CREATE INDEX employee_tags_by_tag ON employee_tags(tag_id);
CREATE INDEX target_tags_by_tag ON target_tags(tag_id);

CREATE VIEW tag_objects AS
    SELECT 'employee' AS target_type, id AS target_id, name AS title
    FROM employees WHERE status IN ('trial','active')
    UNION ALL
    SELECT target_type,target_id,title FROM tag_targets;

CREATE VIEW tag_links AS
    SELECT 'employee' AS target_type, employee_id AS target_id, tag_id, kind FROM employee_tags
    UNION ALL
    SELECT target_type,target_id,tag_id,'topic' FROM target_tags;
