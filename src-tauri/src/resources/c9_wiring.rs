
#[test]
fn single_request_downloads_use_the_part_stall_clock() {
    for (source, marker) in [
        (include_str!("../resources.rs"), "async fn download_verified_progress("),
        (include_str!("../curseforge.rs"), "async fn download("),
    ] {
        let source = crate::storage::executable_source(source);
        let body = source.split_once(marker).unwrap().1.split_once("\n}").unwrap().0;
        assert_eq!(body.matches("within_stall(").count(), 2, "{marker} headers and body");
        let transfers = source.split_once("mod tests;").unwrap().0;
        assert!(!transfers.contains("from_secs(600)") && !transfers.contains("if download { 600 }"));
    }
}

/// A staged resource file is moved in without replacing anything, and the
/// part comes from outside the staged copy.
#[test]
fn c9_resource_parts_live_outside_the_stage_and_publish_without_replacing() {
    let resources = crate::storage::executable_source(include_str!("../resources.rs"));
    let curseforge = crate::storage::executable_source(include_str!("../curseforge.rs"));
    let transactions = crate::storage::executable_source(include_str!("../resource_transactions.rs"));
    let body = |source: &str, marker: &str| -> String {
        let text = source.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("\n}").unwrap().0;
        text.chars().filter(|c| !c.is_whitespace()).collect()
    };
    let modrinth = body(&resources, "async fn download_verified_progress(");
    assert!(!modrinth.contains("part.publish(&"), "a Modrinth file never replaces what is in the stage");
    assert!(modrinth.contains("download_resumable(state,file,&url,directory,&expected,parts,key,&client,progress)"));
    assert!(body(&resources, "async fn download_resumable(").contains("crate::part_store::publish_new_off_task("));
    let install = body(&transactions, "async fn install_from_scan(");
    assert!(install.contains("resource_parts(state,directory)"), "the parts folder is found from the live folder, not next/");
    let download = body(&curseforge, "async fn download(");
    assert!(download.contains("if!download_part(state,&client,&url,file,&expected,reuse,&temporary,progress).await?{"));
    let part = body(&curseforge, "async fn download_part(");
    assert!(part.contains("crate::parts::Reporting{hooks:&control,report:&report,}"), "CurseForge part downloads report byte progress");
    assert!(part.contains("crate::part_store::publish_new_off_task(part,temporary)"), "the part never replaces a file");
    let replace = body(&curseforge, "async fn replace_with_file(");
    assert!(replace.contains("crate::resources::resource_parts(state,directory)"), "found from the live folder, not next/");
}
