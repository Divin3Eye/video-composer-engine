//! Edit plan loading and validation glue.

use anyhow::{Context, Result};
use std::path::Path;
use vce_schema::{validate_plan, Plan, ValidationError};

/// Parse a plan from disk without validating it.
pub fn load_plan(path: impl AsRef<Path>) -> Result<Plan> {
    let path = path.as_ref();
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read plan {}", path.display()))?;
    let plan: Plan = serde_json::from_str(&text)
        .with_context(|| format!("failed to parse plan JSON {}", path.display()))?;
    Ok(plan)
}

/// Parse a plan and run semantic validation.
pub fn load_and_validate(path: impl AsRef<Path>) -> Result<Plan> {
    let plan = load_plan(path)?;
    validate_plan(&plan).map_err(format_validation_errors)?;
    Ok(plan)
}

/// Turn validation failures into a single readable error.
pub fn format_validation_errors(errors: Vec<ValidationError>) -> anyhow::Error {
    let mut message = format!("plan validation failed with {} error(s):", errors.len());
    for error in errors {
        message.push_str("\n  - ");
        message.push_str(&error.to_string());
    }
    anyhow::anyhow!(message)
}
