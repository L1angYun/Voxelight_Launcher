//! Child-only projections. Build evidence from known fields before the provider,
//! progress stream or report can see any tool output.

use crate::{
    assistant::delegation::{INVENTORY, PermissionTier, TROUBLESHOOT, ToolContext, tools},
    resource_catalog::LocalResource,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub(super) async fn read(ctx: &ToolContext, name: &str, args: &Value) -> Result<Value, ()> {
    let execute = || async {
        tools::execute_tool(ctx, name, args, PermissionTier::ReadOnly, false)
            .await
            .map_err(|_| ())
    };
    match name {
        INVENTORY => {
            let id = args["instanceId"].as_str().ok_or(())?;
            let kind = args["resourceType"].as_str().ok_or(())?;
            let rows = resources(ctx, id.to_owned(), kind.to_owned()).await?;
            summarize(kind, &rows)
        }
        TROUBLESHOOT => classification(&execute().await?),
        "get_memory_overview" => memory(execute().await?),
        "list_installed_versions" => versions(execute().await?),
        _ => Err(()),
    }
}

fn memory(mut output: Value) -> Result<Value, ()> {
    output
        .as_object_mut()
        .ok_or(())?
        .retain(|key, value| match key.as_str() {
            "effectiveMode" => matches!(value.as_str(), Some("auto" | "manual")),
            "scope" => matches!(value.as_str(), Some("instance" | "global")),
            "automaticInputsReadable" => value.is_boolean(),
            "totalMb" | "availableMb" | "recommendedMb" | "modCount" | "fallbackMb"
            | "manualMaxMb" | "minMb" => value.is_u64() || value.is_null(),
            _ => false,
        });
    Ok(output)
}

fn versions(mut output: Value) -> Result<Value, ()> {
    for version in output["versions"].as_array_mut().ok_or(())? {
        // Local resolution errors may quote paths or arbitrary metadata.
        version
            .as_object_mut()
            .ok_or(())?
            .retain(|key, value| match key.as_str() {
                "id" => value
                    .as_str()
                    .is_some_and(|id| crate::storage::validate_id(id).is_ok()),
                "type" => matches!(
                    value.as_str(),
                    Some("release" | "snapshot" | "old_alpha" | "old_beta" | "custom")
                ),
                "installed" | "launchable" | "reasonCode" | "javaMajor" => true,
                _ => false,
            });
    }
    Ok(output)
}

// The shared listing already schedules a blocking scan internally. Keep the
// slot until that scan exits, even if Stop drops the receiving child. This
// waiter owns no transcript, provider client, approval or publication sink.
async fn resources(ctx: &ToolContext, id: String, kind: String) -> Result<Vec<LocalResource>, ()> {
    let state = ctx.state.clone();
    let turn = ctx.turn.clone();
    let permit = turn.as_ref().and_then(|turn| turn.permit.upgrade());
    let (send, receive) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _permit = permit;
        if send.is_closed() || turn.is_some_and(|turn| turn.stopped() || turn.expired()) {
            return;
        }
        let rows = tools::instance_resources(&state, &id, kind).await;
        let _ = send.send(rows.map_err(|_| ()));
    });
    receive.await.map_err(|_| ())?
}

fn summarize(kind: &str, rows: &[LocalResource]) -> Result<Value, ()> {
    let enabled = rows.iter().filter(|row| row.enabled).count();
    let mut summary = json!({
        "resourceType":kind, "count":rows.len(), "enabled":enabled, "disabled":rows.len()-enabled
    });
    if kind != "mod" {
        return Ok(summary);
    }

    // The display descriptor exposes one primary ID per archive. Compare
    // those locally and disclose only counts, never identifiers or ranges.
    let mut loaders = BTreeMap::<String, usize>::new();
    let mut primary = HashSet::new();
    let mut duplicate = HashSet::new();
    let mut required = HashSet::new();
    let mut incompatible = HashSet::new();
    let mut unknown = 0;
    for row in rows.iter().filter(|row| row.enabled) {
        let Some(metadata) = &row.metadata else {
            unknown += 1;
            continue;
        };
        let descriptor = serde_json::to_value(metadata).map_err(|_| ())?;
        let loader = match descriptor["loader"].as_str() {
            Some(name @ ("fabric" | "quilt" | "forge" | "neoforge" | "legacyForge")) => name,
            _ => "other",
        };
        *loaders.entry(loader.to_owned()).or_default() += 1;
        let id = descriptor["modId"].as_str().ok_or(())?;
        if !primary.insert(id.to_owned()) {
            duplicate.insert(id.to_owned());
        }
        for dependency in descriptor["dependencies"].as_array().ok_or(())? {
            let set = match dependency["kind"].as_str() {
                Some("required") => &mut required,
                Some("incompatible") => &mut incompatible,
                _ => continue,
            };
            set.insert(dependency["id"].as_str().ok_or(())?.to_owned());
        }
    }
    summary["loaderCounts"] = json!(loaders);
    summary["unknownMetadata"] = json!(unknown);
    summary["duplicatePrimaryIds"] = json!(duplicate.len());
    summary["unmatchedRequiredIds"] = json!(required.difference(&primary).count());
    summary["presentIncompatibleIds"] = json!(incompatible.intersection(&primary).count());
    Ok(summary)
}

fn classification(output: &Value) -> Result<Value, ()> {
    let kind = output["kind"].as_str().ok_or(())?;
    let cause = match kind {
        "memory" => Some("Memory exhausted or heap reservation failed"),
        "java" => Some("Java class version mismatch"),
        "mods" => Some("Mod resolution or initialization failure"),
        "graphics" => Some("Graphics context initialization failure"),
        "directory" => Some("File access denied"),
        "empty" | "unknown" => None,
        _ => return Err(()),
    };
    let source = match output["source"].as_str() {
        Some(source @ ("latest.log" | "crash-report" | "java-output" | "hs_err" | "none")) => source,
        _ => return Err(()),
    };
    Ok(json!({
        // The rule's own word for the cause. Names from the log stay out.
        "kind":kind, "rule":output["finding"]["cause"], "possibleCause":cause, "source":source,
        "sourceTruncated":output["sourceTruncated"].as_bool().ok_or(())?
    }))
}
