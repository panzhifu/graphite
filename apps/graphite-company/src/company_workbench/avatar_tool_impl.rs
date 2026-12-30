//! Typed Tool implementation for AvatarTool.

use super::*;

impl Tool<CompanyPermissionContext> for AvatarTool {
    type Args = AvatarArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        match self.op {
            AvatarOp::Spec => schema_for_type::<AvatarSpecArgs>(),
            AvatarOp::Read => schema_for_type::<AvatarReadArgs>(),
            AvatarOp::Eval => schema_for_type::<AvatarEvalArgs>(),
            AvatarOp::Preview => schema_for_type::<AvatarPreviewArgs>(),
            AvatarOp::Save => schema_for_type::<AvatarSaveArgs>(),
            AvatarOp::Rollback => schema_for_type::<AvatarRollbackArgs>(),
        }
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::AVATAR_EDIT_SELF).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<AvatarArgs> {
        match self.op {
            AvatarOp::Spec => serde_json::from_value::<AvatarSpecArgs>(arguments)
                .map(AvatarArgs::Spec)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            AvatarOp::Read => serde_json::from_value::<AvatarReadArgs>(arguments)
                .map(AvatarArgs::Read)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            AvatarOp::Eval => serde_json::from_value::<AvatarEvalArgs>(arguments)
                .map(AvatarArgs::Eval)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            AvatarOp::Preview => serde_json::from_value::<AvatarPreviewArgs>(arguments)
                .map(AvatarArgs::Preview)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            AvatarOp::Save => serde_json::from_value::<AvatarSaveArgs>(arguments)
                .map(AvatarArgs::Save)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
            AvatarOp::Rollback => serde_json::from_value::<AvatarRollbackArgs>(arguments)
                .map(AvatarArgs::Rollback)
                .map_err(|error| {
                    AgentError::InvalidArguments(format!("invalid arguments: {error}"))
                }),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: AvatarArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match (self.op, args) {
            (AvatarOp::Spec, AvatarArgs::Spec(args)) => spec(&args)?,
            (AvatarOp::Read, AvatarArgs::Read(args)) => read(ctx, &args)?,
            (AvatarOp::Eval, AvatarArgs::Eval(args)) => eval(&args)?,
            (AvatarOp::Preview, AvatarArgs::Preview(args)) => preview(ctx, &args)?,
            (AvatarOp::Save, AvatarArgs::Save(args)) => save(ctx, &args)?,
            (AvatarOp::Rollback, AvatarArgs::Rollback(args)) => rollback(ctx, &args)?,
            _ => return Err(invalid("arguments do not match avatar operation")),
        };
        Ok(ToolOutput::json(value))
    }
}
