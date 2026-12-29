//! Supported game versions for one mod, independent of the installation target.

use serde::Serialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModSupportRow {
    pub game_version: String,
    pub loaders: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModSupportPage {
    pub versions: Vec<ModSupportRow>,
    pub next_offset: Option<u32>,
    pub limited: bool,
}

/// Each pair belongs to one file. Keep its game versions even if it names no loaders.
pub(crate) fn support_rows(
    files: impl IntoIterator<Item = (Vec<String>, Vec<String>)>,
) -> Vec<ModSupportRow> {
    let mut rows = Vec::new();
    let mut positions = HashMap::new();
    for (versions, loaders) in files {
        let loaders: Vec<_> = loaders
            .iter()
            .map(|loader| loader.trim())
            .filter(|loader| !loader.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        for version in versions {
            let version = version.trim();
            if version.is_empty() {
                continue;
            }
            let index = *positions
                .entry(version.to_ascii_lowercase())
                .or_insert_with(|| {
                    rows.push(ModSupportRow {
                        game_version: version.to_owned(),
                        loaders: Vec::new(),
                    });
                    rows.len() - 1
                });
            let supported = &mut rows[index].loaders;
            for loader in &loaders {
                if !supported.contains(loader) {
                    supported.push(loader.clone());
                }
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    fn file(versions: &[&str], loaders: &[&str]) -> (Vec<String>, Vec<String>) {
        (
            versions.iter().map(|s| s.to_string()).collect(),
            loaders.iter().map(|s| s.to_string()).collect(),
        )
    }

    #[test]
    fn only_merges_loaders_declared_for_each_game_version() {
        let rows = support_rows([
            file(&["1.21", "1.20.6"], &["Fabric", "Quilt"]),
            file(&["1.20.6", "1.12.2"], &["Forge"]),
            file(&["1.21"], &["fabric"]),
            file(&[], &["NeoForge"]),
        ]);
        assert_eq!(
            to_value(rows).unwrap(),
            json!([
                { "gameVersion": "1.21", "loaders": ["fabric", "quilt"] },
                { "gameVersion": "1.20.6", "loaders": ["fabric", "quilt", "forge"] },
                { "gameVersion": "1.12.2", "loaders": ["forge"] }
            ])
        );
    }

    #[test]
    fn keeps_snapshots_and_unlabelled_versions_without_guessing_a_loader() {
        let rows = support_rows([
            file(&[" 24w14a ", "", "  "], &["  ", " NeoForge ", "neoforge"]),
            file(&["24W14A"], &["NEOFORGE"]),
            file(&["1.8.9", "1.8.9"], &[]),
            file(&["b1.7.3"], &["Babric"]),
        ]);
        assert_eq!(
            to_value(rows).unwrap(),
            json!([
                { "gameVersion": "24w14a", "loaders": ["neoforge"] },
                { "gameVersion": "1.8.9", "loaders": [] },
                { "gameVersion": "b1.7.3", "loaders": ["babric"] }
            ])
        );
    }

    #[test]
    fn includes_files_beyond_the_first_details_page() {
        let files = (0..40).map(|n| (vec![format!("1.{n}")], vec!["forge".into()]));
        let rows = support_rows(files);
        assert_eq!(rows.len(), 40);
        assert_eq!(rows[39].game_version, "1.39");
    }

    #[test]
    fn page_reports_source_offset_and_limits_independently_of_row_count() {
        let mut page = ModSupportPage {
            versions: vec![],
            next_offset: Some(50),
            limited: false,
        };
        assert_eq!(
            to_value(&page).unwrap(),
            json!({ "versions": [], "nextOffset": 50, "limited": false })
        );
        page.next_offset = None;
        page.limited = true;
        assert_eq!(
            to_value(&page).unwrap(),
            json!({ "versions": [], "nextOffset": null, "limited": true })
        );
    }
}
