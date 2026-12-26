CREATE TABLE pilot_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    schema_version INTEGER NOT NULL,
    home_key TEXT NOT NULL,
    imported_at INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

CREATE TABLE organization (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    root TEXT NOT NULL
) STRICT;

CREATE TABLE departments (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    parent_id INTEGER REFERENCES departments(id),
    CHECK (parent_id IS NOT id)
) STRICT;

CREATE TABLE roles (
    id TEXT PRIMARY KEY,
    department_id INTEGER NOT NULL REFERENCES departments(id),
    title TEXT NOT NULL,
    UNIQUE (department_id, title)
) STRICT;

CREATE TABLE employees (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT,
    status TEXT NOT NULL CHECK (status IN ('trial','active','departed','unassigned')),
    department_id INTEGER REFERENCES departments(id),
    direction TEXT NOT NULL,
    acting TEXT,
    manager_id TEXT REFERENCES employees(id) DEFERRABLE INITIALLY DEFERRED,
    start_date TEXT,
    CHECK (manager_id IS NOT id)
) STRICT;

CREATE TABLE employee_roles (
    employee_id TEXT NOT NULL REFERENCES employees(id),
    role_id TEXT NOT NULL REFERENCES roles(id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (employee_id, role_id),
    UNIQUE (employee_id, position)
) STRICT;

CREATE TABLE skills (id TEXT PRIMARY KEY, label TEXT) STRICT;

CREATE TABLE employee_skills (
    employee_id TEXT NOT NULL REFERENCES employees(id),
    skill_id TEXT NOT NULL REFERENCES skills(id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (employee_id, skill_id),
    UNIQUE (employee_id, position)
) STRICT;

CREATE TABLE appointments (
    employee_id TEXT NOT NULL REFERENCES employees(id),
    role TEXT NOT NULL REFERENCES roles(id),
    reports_to TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('trial','active','departed')),
    start_date TEXT NOT NULL,
    end_date TEXT,
    review TEXT,
    limits TEXT,
    PRIMARY KEY (employee_id, role, start_date),
    CHECK ((status = 'departed') = (end_date IS NOT NULL))
) STRICT;

CREATE TABLE reviews (
    employee_id TEXT NOT NULL,
    role TEXT NOT NULL,
    start_date TEXT NOT NULL,
    task TEXT NOT NULL,
    source_file TEXT NOT NULL UNIQUE,
    original_json TEXT NOT NULL,
    PRIMARY KEY (employee_id, task),
    FOREIGN KEY (employee_id, role, start_date) REFERENCES appointments(employee_id, role, start_date)
) STRICT;
