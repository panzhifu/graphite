//! Department-scoped capability overrides stored in `agent_company.db`.
//!
//! Departments live on the company canvas and are resolved through
//! `OrganizationPolicy`; this table only stores overrides keyed by the
//! stable department id.

use super::*;

impl CompanyPermissions {
    pub fn department_overrides(&self, department_id: i64) -> AppResult<Vec<PermissionOverride>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT capability, effect FROM company_department_grants
                 WHERE department_id = ?1 ORDER BY capability",
            )
            .map_err(|error| sqlite("listing department overrides", error))?;
        let rows = statement
            .query_map(params![department_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| sqlite("reading department overrides", error))?;
        let mut overrides = Vec::new();
        for row in rows {
            let (capability, effect) =
                row.map_err(|error| sqlite("reading department override", error))?;
            overrides.push(PermissionOverride {
                capability,
                effect: OverrideEffect::parse(&effect)?,
            });
        }
        Ok(overrides)
    }

    pub fn set_department_override(
        &mut self,
        actor: &str,
        department_id: i64,
        capability: &str,
        effect: OverrideEffect,
    ) -> AppResult<()> {
        let actor = employee_id_or_operator(actor)?;
        if department_id <= 0 {
            return Err(invalid("无效的部门编号"));
        }
        let capability = parse_capability(capability)?;
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting department override", error))?;
        tx.execute(
            "INSERT INTO company_department_grants(department_id, capability, effect, granted_by, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(department_id, capability) DO UPDATE SET
                effect = excluded.effect,
                granted_by = excluded.granted_by,
                updated_at = excluded.updated_at",
            params![
                department_id,
                capability,
                effect.as_str(),
                actor,
                now()
            ],
        )
        .map_err(|error| sqlite("updating department override", error))?;
        audit(
            &tx,
            &actor,
            &format!("department:{department_id}"),
            match effect {
                OverrideEffect::Grant => "department.grant",
                OverrideEffect::Revoke => "department.revoke",
            },
            Some(&capability),
            None,
        )?;
        tx.commit()
            .map_err(|error| sqlite("committing department override", error))?;
        Ok(())
    }

    pub fn clear_department_override(
        &mut self,
        actor: &str,
        department_id: i64,
        capability: &str,
    ) -> AppResult<()> {
        let actor = employee_id_or_operator(actor)?;
        if department_id <= 0 {
            return Err(invalid("无效的部门编号"));
        }
        let capability = parse_capability(capability)?;
        let tx = self
            .connection
            .transaction()
            .map_err(|error| sqlite("starting department override removal", error))?;
        let removed = tx
            .execute(
                "DELETE FROM company_department_grants
                 WHERE department_id = ?1 AND capability = ?2",
                params![department_id, capability],
            )
            .map_err(|error| sqlite("removing department override", error))?;
        if removed > 0 {
            audit(
                &tx,
                &actor,
                &format!("department:{department_id}"),
                "department.clear_override",
                Some(&capability),
                None,
            )?;
        }
        tx.commit()
            .map_err(|error| sqlite("committing department override removal", error))?;
        Ok(())
    }

    /// Explicit department overrides issued by `actor` (delegation edges).
    pub fn department_grants_issued_by(&self, actor: &str) -> AppResult<Vec<(i64, String)>> {
        let actor = parse_employee_id(actor)?;
        let mut statement = self
            .connection
            .prepare(
                "SELECT department_id, capability FROM company_department_grants
                 WHERE granted_by = ?1 AND effect = 'grant'
                 ORDER BY department_id, capability",
            )
            .map_err(|error| sqlite("listing delegated department grants", error))?;
        let rows = statement
            .query_map(params![actor], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| sqlite("reading delegated department grant", error))?;
        let mut grants = Vec::new();
        for row in rows {
            grants.push(row.map_err(|error| sqlite("reading delegated department grant", error))?);
        }
        Ok(grants)
    }

    /// Effective capabilities with department subtree overrides applied between
    /// the level preset and the employee's own overrides.
    ///
    /// `department_chain` is nearest-first (self, parent, ...), matching
    /// `OrganizationPolicy::department_chain`. It is applied root-to-leaf so a
    /// child department's override wins over its ancestor's.
    pub fn effective_capabilities_with_departments(
        &self,
        employee_id: &str,
        department_chain: &[i64],
    ) -> AppResult<BTreeSet<String>> {
        let id = parse_employee_id(employee_id)?;
        let level = self.employee_level(&id)?.unwrap_or(DEFAULT_LEVEL);
        let mut capabilities = self
            .level(level)?
            .ok_or_else(|| invalid(format!("权限等级 {level} 不存在")))?
            .capabilities;
        for department_id in department_chain.iter().rev() {
            for entry in self.department_overrides(*department_id)? {
                match entry.effect {
                    OverrideEffect::Grant => {
                        capabilities.insert(entry.capability);
                    }
                    OverrideEffect::Revoke => {
                        capabilities.remove(&entry.capability);
                    }
                }
            }
        }
        for entry in self.overrides(&id)? {
            match entry.effect {
                OverrideEffect::Grant => {
                    capabilities.insert(entry.capability);
                }
                OverrideEffect::Revoke => {
                    capabilities.remove(&entry.capability);
                }
            }
        }
        Ok(capabilities)
    }
}
