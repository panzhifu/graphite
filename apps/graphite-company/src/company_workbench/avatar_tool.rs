//! Native employee avatar modeling tools backed by `pg-employee`/`pg-modeler`.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use graphite_company_model::EmployeeId;
use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};
use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_employee::directory::{EmployeeDirectory, is_canvas_visible};
use pg_error::AppError;
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS company_avatar_recipes (
    employee_id TEXT PRIMARY KEY,
    recipe_json TEXT NOT NULL,
    version INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS company_avatar_recipe_history (
    employee_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    recipe_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (employee_id, version)
);
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarOp {
    Spec,
    Read,
    Eval,
    Preview,
    Save,
    Rollback,
}

impl AvatarOp {
    pub const ALL: [Self; 6] = [
        Self::Spec,
        Self::Read,
        Self::Eval,
        Self::Preview,
        Self::Save,
        Self::Rollback,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Spec => "company.avatar.spec",
            Self::Read => "company.avatar.read",
            Self::Eval => "company.avatar.eval",
            Self::Preview => "company.avatar.preview",
            Self::Save => "company.avatar.save",
            Self::Rollback => "company.avatar.rollback",
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Save | Self::Rollback => ToolRisk::Write,
            _ => ToolRisk::ReadOnly,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Spec => {
                "Read a concise modeling reference for employee avatars: recipe schema, primitives, PBR materials, diagnostics and save workflow. Use topic=overview|primitives|materials|diagnostics|workflow."
            }
            Self::Read => {
                "Read an employee's current avatar metadata and last saved modeling recipe (source JSON) with its recipe version. Defaults to the calling employee; reading another employee requires company.avatar.edit_other."
            }
            Self::Eval => {
                "Compile and validate an avatar recipe JSON without saving. Returns structured geometry diagnostics (parts, bounds, vertex/triangle counts, materials, volumes) or an ok=false error for self-correction."
            }
            Self::Preview => {
                "Render a 512px preview PNG of an avatar recipe to the company data directory and return its path plus diagnostics. Does not change the employee avatar."
            }
            Self::Save => {
                "Compile a validated avatar recipe into a standard PBR GLB and save it as the employee's avatar, storing the recipe and a new recipe version with audit. Defaults to yourself (company.avatar.edit_self); saving another employee requires company.avatar.edit_other."
            }
            Self::Rollback => {
                "Restore an earlier saved avatar recipe version for yourself (or another employee with company.avatar.edit_other), compile it into the standard PBR GLB, save it as a new current version and audit the rollback."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Spec => json!({
                "type": "object",
                "properties": {
                    "topic": {"type": "string", "enum": ["overview", "primitives", "materials", "diagnostics", "workflow"]}
                },
                "additionalProperties": false
            }),
            Self::Read => json!({
                "type": "object",
                "properties": {
                    "employee_id": {"type": "string", "description": "Optional employee id (GH-xxxx); defaults to yourself."}
                },
                "additionalProperties": false
            }),
            Self::Eval => json!({
                "type": "object",
                "properties": {
                    "recipe": {"type": "object", "description": "Avatar recipe JSON object."}
                },
                "required": ["recipe"],
                "additionalProperties": false
            }),
            Self::Preview => json!({
                "type": "object",
                "properties": {
                    "recipe": {"type": "object", "description": "Avatar recipe JSON object."},
                    "angle_deg": {"type": "number", "minimum": -360, "maximum": 360},
                    "side": {"type": "integer", "minimum": 64, "maximum": 1024}
                },
                "required": ["recipe"],
                "additionalProperties": false
            }),
            Self::Save => json!({
                "type": "object",
                "properties": {
                    "recipe": {"type": "object", "description": "Avatar recipe JSON object."},
                    "employee_id": {"type": "string", "description": "Optional target employee id; defaults to yourself."}
                },
                "required": ["recipe"],
                "additionalProperties": false
            }),
            Self::Rollback => json!({
                "type": "object",
                "properties": {
                    "version": {"type": "integer", "minimum": 1},
                    "employee_id": {"type": "string", "description": "Optional target employee id; defaults to yourself."}
                },
                "required": ["version"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct AvatarTool {
    op: AvatarOp,
}

impl AvatarTool {
    pub fn all() -> Vec<Self> {
        AvatarOp::ALL.into_iter().map(Self::new).collect()
    }

    fn new(op: AvatarOp) -> Self {
        Self { op }
    }
}

impl Tool<CompanyPermissionContext> for AvatarTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.op.name().into(),
            description: self.op.description().into(),
            parameters: self.op.parameters(),
            risk: self.op.risk(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::AVATAR_EDIT_SELF).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let value = match self.op {
            AvatarOp::Spec => spec(object)?,
            AvatarOp::Read => read(ctx, object)?,
            AvatarOp::Eval => eval(object)?,
            AvatarOp::Preview => preview(ctx, object)?,
            AvatarOp::Save => save(ctx, object)?,
            AvatarOp::Rollback => rollback(ctx, object)?,
        };
        serde_json::to_string(&value).map_err(|error| invalid(&format!("serialize: {error}")))
    }
}

fn spec(object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["topic"])?;
    let topic = optional_str(object, "topic")?.unwrap_or("overview");
    let text = match topic {
        "overview" => {
            "Avatar recipe schema_version=2, employee_id=GH-xxxx, title, intent, parts[]. Each part has kind, color (#RRGGBB), optional name/gloss/metallic/roughness/center/rotation and kind-specific fields. Always eval first, then preview, then save. Recipe is stored with the avatar so read returns your current source recipe."
        }
        "primitives" => {
            "kinds: ellipsoid{radii:[x,y,z]}, box{radii,exponent(0.2..1, default .5)}, prism{radii,sides(3..12)}, cylinder{radius,height,sides(6..128, default 24)}, cone{radius,height,sides}, torus{radius,tube,sides,rings}, tube{points:[[x,y,z,r],..](2..64)}, wing{sections:[[x,y,z,height,depth],..](2..64)}. center/rotation(degrees X then Y then Z) are optional. Coordinate/radius limits: |coord|<=100, radii 0.001..100, total vertices<=200000, triangles<=400000, parts<=128."
        }
        "materials" => {
            "Every part uses a PBR metallic-roughness material built from color (#RRGGBB sRGB -> linear base color), metallic 0..1 (default 0), roughness 0..1 (default 1-gloss), gloss 0..1 (default 0.35). Different materials need separate parts. Colors and gloss are per part, not per face."
        }
        "diagnostics" => {
            "eval returns ok, employee_id, title, intent, glb_bytes and diagnostics: parts[] with name, material{base_color,metallic,roughness}, vertices, triangles, bbox, volume, plus overall bounds. Geometry errors return ok=false with a clear message; fix and call eval again. Preview renders 512px PNG and returns its path."
        }
        "workflow" => {
            "1) company.avatar.read to inspect your current recipe/version. 2) Edit or build recipe JSON (schema_version=2, employee_id must match target). 3) company.avatar.eval until ok=true and diagnostics look right. 4) company.avatar.preview to inspect. 5) company.avatar.save to persist the standard PBR GLB and recipe version; every save is audited and allowed repeatedly for yourself; company.avatar.read lists recipe history and company.avatar.rollback restores a prior version."
        }
        _ => return Err(invalid("unknown spec topic")),
    };
    Ok(json!({"topic": topic, "spec": text}))
}

fn read(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["employee_id"])?;
    let target = target_employee(ctx, object)?;
    authorize_target(ctx, &target)?;
    let directory = open_directory(ctx)?;
    let snapshot = directory.snapshot().map_err(directory_error)?;
    let id = parse_id(&target)?;
    let node = snapshot
        .employee(&id)
        .filter(|node| is_canvas_visible(node.profile.status))
        .ok_or_else(|| invalid("员工不在任"))?;
    let mut result = json!({
        "ok": true,
        "employee_id": target,
        "name": node.profile.name,
        "department": node.profile.department.as_ref().map(|d| d.name.clone()),
        "has_avatar": node.avatar.is_some(),
    });
    if node.avatar.is_some()
        && let Ok(bytes) = directory.avatar_bytes(&id)
        && let Ok(model) = pg_employee::Model::from_glb(&bytes, &id.to_string())
    {
        result["metadata"] = json!({"title": model.title(), "intent": model.intent()});
    }
    let history = load_history(ctx, &target)?;
    result["history"] = json!(
        history
            .iter()
            .map(|(version, updated_at)| json!({"version": version, "updated_at": updated_at}))
            .collect::<Vec<_>>()
    );
    let recipe = load_recipe(ctx, &target)?;
    if let Some((text, version, updated_at)) = recipe {
        let parsed = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
        result["recipe_version"] = json!(version);
        result["updated_at"] = json!(updated_at);
        result["recipe"] = parsed;
        result["has_recipe"] = json!(true);
    } else {
        result["has_recipe"] = json!(false);
    }
    Ok(result)
}

fn eval(object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["recipe"])?;
    let recipe = object
        .get("recipe")
        .ok_or_else(|| invalid("recipe is required"))?;
    if !recipe.is_object() {
        return Err(invalid("recipe must be an object"));
    }
    let compiled = match compile_value(recipe) {
        Ok(value) => value,
        Err(error) => return Ok(json!({"ok": false, "error": error})),
    };
    Ok(json!({
        "ok": true,
        "employee_id": compiled.model.employee_id(),
        "title": compiled.model.title(),
        "intent": compiled.model.intent(),
        "glb_bytes": compiled.glb.len(),
        "diagnostics": compiled.model.scene().diagnostics(),
    }))
}

fn preview(ctx: &CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["recipe", "angle_deg", "side"])?;
    let recipe = object
        .get("recipe")
        .ok_or_else(|| invalid("recipe is required"))?;
    if !recipe.is_object() {
        return Err(invalid("recipe must be an object"));
    }
    let angle = object
        .get("angle_deg")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if !angle.is_finite() {
        return Err(invalid("angle_deg must be finite"));
    }
    let side = object.get("side").and_then(Value::as_u64).unwrap_or(512);
    if !(64..=1024).contains(&side) {
        return Err(invalid("side must be between 64 and 1024"));
    }
    let compiled = match compile_value(recipe) {
        Ok(value) => value,
        Err(error) => return Ok(json!({"ok": false, "error": error})),
    };
    let rgba = compiled
        .model
        .render(side as u32, angle.to_radians() as f32)
        .map_err(|error| tool_error(AppError::new(pg_error::ErrorCode::InvalidArgument, error)))?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, side as u32, side as u32, ExtendedColorType::Rgba8)
        .map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::Internal,
                format!("PNG encode failed: {error}"),
            ))
        })?;
    let root = ctx.workspace.config_root.clone();
    let dir = root.join("agent-company").join("avatar-previews");
    std::fs::create_dir_all(&dir).map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            format!("create preview dir failed: {error}"),
        ))
    })?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path: PathBuf = dir.join(format!("{}-{stamp}.png", compiled.model.employee_id()));
    std::fs::write(&path, &png).map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            format!("write preview failed: {error}"),
        ))
    })?;
    Ok(json!({
        "ok": true,
        "employee_id": compiled.model.employee_id(),
        "title": compiled.model.title(),
        "preview_path": path.to_string_lossy(),
        "side": side,
        "angle_deg": angle,
        "png_bytes": png.len(),
        "diagnostics": compiled.model.scene().diagnostics(),
    }))
}

fn save(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["recipe", "employee_id"])?;
    let target = target_employee(ctx, object)?;
    authorize_target(ctx, &target)?;
    let recipe = object
        .get("recipe")
        .ok_or_else(|| invalid("recipe is required"))?;
    if !recipe.is_object() {
        return Err(invalid("recipe must be an object"));
    }
    let compiled = match compile_value(recipe) {
        Ok(value) => value,
        Err(error) => return Ok(json!({"ok": false, "error": error})),
    };
    if compiled.model.employee_id() != target {
        return Ok(json!({
            "ok": false,
            "error": format!(
                "recipe employee_id ({}) must match target employee ({target})",
                compiled.model.employee_id()
            )
        }));
    }
    let directory = open_directory(ctx)?;
    let id = parse_id(&target)?;
    let snapshot = directory.snapshot().map_err(directory_error)?;
    if snapshot
        .employee(&id)
        .is_none_or(|node| !is_canvas_visible(node.profile.status))
    {
        return Err(invalid("target employee is not active"));
    }
    let binding = directory.employee_binding(&id).map_err(directory_error)?;
    directory
        .set_employee_avatar(&id, binding.version, &compiled.glb)
        .map_err(directory_error)?;
    let recipe_text =
        serde_json::to_string(recipe).map_err(|error| invalid(&format!("recipe: {error}")))?;
    let version = store_recipe(ctx, &target, &recipe_text)?;
    let capability = if target == ctx.actor {
        capabilities::AVATAR_EDIT_SELF
    } else {
        capabilities::AVATAR_EDIT_OTHER
    };
    ctx.permissions
        .record_audit(
            &ctx.actor,
            &target,
            "avatar.save",
            Some(capability),
            Some(&format!(
                "title={} recipe_version={} glb_bytes={}",
                compiled.model.title(),
                version,
                compiled.glb.len()
            )),
        )
        .map_err(tool_error)?;
    Ok(json!({
        "ok": true,
        "employee_id": target,
        "title": compiled.model.title(),
        "intent": compiled.model.intent(),
        "recipe_version": version,
        "glb_bytes": compiled.glb.len(),
        "diagnostics": compiled.model.scene().diagnostics(),
    }))
}

fn rollback(ctx: &mut CompanyPermissionContext, object: &Map<String, Value>) -> AgentResult<Value> {
    check_keys(object, &["version", "employee_id"])?;
    let target = target_employee(ctx, object)?;
    authorize_target(ctx, &target)?;
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or_else(|| invalid("version must be a positive integer"))? as i64;
    let Some(recipe_json) = load_history_recipe(ctx, &target, version)? else {
        return Ok(json!({"ok": false, "error": format!("配方版本 {version} 不存在")}));
    };
    let recipe: Value = serde_json::from_str(&recipe_json)
        .map_err(|error| invalid(&format!("stored recipe invalid: {error}")))?;
    let compiled = match compile_value(&recipe) {
        Ok(value) => value,
        Err(error) => return Ok(json!({"ok": false, "error": error})),
    };
    if compiled.model.employee_id() != target {
        return Ok(json!({"ok": false, "error": "stored recipe employee_id mismatch"}));
    }
    let directory = open_directory(ctx)?;
    let id = parse_id(&target)?;
    if directory
        .snapshot()
        .map_err(directory_error)?
        .employee(&id)
        .is_none_or(|node| !is_canvas_visible(node.profile.status))
    {
        return Err(invalid("target employee is not active"));
    }
    let binding = directory.employee_binding(&id).map_err(directory_error)?;
    directory
        .set_employee_avatar(&id, binding.version, &compiled.glb)
        .map_err(directory_error)?;
    let new_version = store_recipe(ctx, &target, &recipe_json)?;
    let capability = if target == ctx.actor {
        capabilities::AVATAR_EDIT_SELF
    } else {
        capabilities::AVATAR_EDIT_OTHER
    };
    ctx.permissions
        .record_audit(
            &ctx.actor,
            &target,
            "avatar.rollback",
            Some(capability),
            Some(&format!("from_version={version} new_version={new_version}")),
        )
        .map_err(tool_error)?;
    Ok(json!({
        "ok": true,
        "employee_id": target,
        "rolled_back_from": version,
        "recipe_version": new_version,
        "title": compiled.model.title(),
        "glb_bytes": compiled.glb.len(),
    }))
}

struct Compiled {
    model: pg_employee::Model,
    glb: Vec<u8>,
}

fn compile_value(recipe: &Value) -> Result<Compiled, String> {
    let bytes = serde_json::to_vec(recipe).map_err(|error| format!("recipe JSON: {error}"))?;
    if bytes.len() > 1024 * 1024 {
        return Err("recipe exceeds 1 MiB".into());
    }
    let compiled = pg_employee::compile_recipe(&bytes)?;
    Ok(Compiled {
        model: compiled.model,
        glb: compiled.glb,
    })
}

fn target_employee(
    ctx: &CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<String> {
    let target = match optional_str(object, "employee_id")? {
        Some(id) => id.to_owned(),
        None => ctx.actor.clone(),
    };
    parse_id(&target)?;
    Ok(target)
}

fn authorize_target(ctx: &CompanyPermissionContext, target: &str) -> AgentResult<()> {
    if ctx.actor == "operator" || target == ctx.actor {
        return Ok(());
    }
    let caps = ctx
        .permissions
        .effective_capabilities(&ctx.actor)
        .map_err(tool_error)?;
    if !caps.contains(capabilities::AVATAR_EDIT_OTHER) {
        return Err(tool_error(AppError::new(
            pg_error::ErrorCode::PermissionDenied,
            "只能查看或修改自己的形象；修改他人需要 company.avatar.edit_other",
        )));
    }
    Ok(())
}

fn parse_id(value: &str) -> AgentResult<EmployeeId> {
    EmployeeId::parse(value).map_err(|error| invalid(&error.to_string()))
}

fn open_directory(ctx: &CompanyPermissionContext) -> AgentResult<EmployeeDirectory> {
    EmployeeDirectory::open_at(&ctx.workspace.config_root).map_err(directory_error)
}

fn directory_error(error: pg_employee::directory::DirectoryError) -> AgentError {
    tool_error(AppError::new(
        pg_error::ErrorCode::InvalidArgument,
        error.to_string(),
    ))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

fn recipe_db(ctx: &CompanyPermissionContext) -> AgentResult<Connection> {
    let path = ctx.workspace.database_path().map_err(tool_error)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                format!("create data dir: {error}"),
            ))
        })?;
    }
    let connection = Connection::open(&path).map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            format!("open company db: {error}"),
        ))
    })?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                error.to_string(),
            ))
        })?;
    connection.execute_batch(SCHEMA).map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            error.to_string(),
        ))
    })?;
    Ok(connection)
}

fn load_recipe(
    ctx: &CompanyPermissionContext,
    employee_id: &str,
) -> AgentResult<Option<(String, i64, i64)>> {
    let connection = recipe_db(ctx)?;
    connection
        .query_row(
            "SELECT recipe_json, version, updated_at FROM company_avatar_recipes WHERE employee_id = ?1",
            params![employee_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                error.to_string(),
            ))
        })
}

fn load_history(ctx: &CompanyPermissionContext, employee_id: &str) -> AgentResult<Vec<(i64, i64)>> {
    let connection = recipe_db(ctx)?;
    let mut statement = connection
        .prepare(
            "SELECT version, updated_at FROM company_avatar_recipe_history
             WHERE employee_id = ?1 ORDER BY version DESC LIMIT 20",
        )
        .map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                error.to_string(),
            ))
        })?;
    let rows = statement
        .query_map(params![employee_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                error.to_string(),
            ))
        })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                error.to_string(),
            ))
        })?);
    }
    Ok(out)
}

fn load_history_recipe(
    ctx: &CompanyPermissionContext,
    employee_id: &str,
    version: i64,
) -> AgentResult<Option<String>> {
    let connection = recipe_db(ctx)?;
    connection
        .query_row(
            "SELECT recipe_json FROM company_avatar_recipe_history WHERE employee_id = ?1 AND version = ?2",
            params![employee_id, version],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| tool_error(AppError::new(pg_error::ErrorCode::StorageIoError, error.to_string())))
}

fn store_recipe(
    ctx: &CompanyPermissionContext,
    employee_id: &str,
    recipe_json: &str,
) -> AgentResult<i64> {
    let mut connection = recipe_db(ctx)?;
    let tx = connection.transaction().map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            error.to_string(),
        ))
    })?;
    let previous: Option<i64> = tx
        .query_row(
            "SELECT version FROM company_avatar_recipes WHERE employee_id = ?1",
            params![employee_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| {
            tool_error(AppError::new(
                pg_error::ErrorCode::StorageIoError,
                error.to_string(),
            ))
        })?;
    let version = previous.unwrap_or(0) + 1;
    let updated = now();
    tx.execute(
        "INSERT INTO company_avatar_recipes(employee_id, recipe_json, version, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(employee_id) DO UPDATE SET
            recipe_json = excluded.recipe_json,
            version = excluded.version,
            updated_at = excluded.updated_at",
        params![employee_id, recipe_json, version, updated],
    )
    .map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            error.to_string(),
        ))
    })?;
    tx.execute(
        "INSERT OR REPLACE INTO company_avatar_recipe_history(employee_id, version, recipe_json, updated_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![employee_id, version, recipe_json, updated],
    )
    .map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            error.to_string(),
        ))
    })?;
    tx.commit().map_err(|error| {
        tool_error(AppError::new(
            pg_error::ErrorCode::StorageIoError,
            error.to_string(),
        ))
    })?;
    Ok(version)
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(&format!("unknown argument {key}")));
    }
    Ok(())
}

fn optional_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<Option<&'a str>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.trim())),
        Some(_) => Err(invalid(&format!("{key} must be a non-empty string"))),
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("company.avatar: {message}"))
}

fn tool_error(error: AppError) -> AgentError {
    AgentError::ToolFailed {
        name: "company.avatar".into(),
        message: error.to_string(),
    }
}

#[cfg(test)]
#[path = "avatar_tool_tests.rs"]
mod tests;
