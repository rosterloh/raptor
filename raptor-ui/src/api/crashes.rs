//! Crash and reboot reports, crash groups and the health of sets and targets.

use raptor_api_types::*;

use super::{ApiResult, NO_BODY, base, get_json, list_path, net, send, with_sort};
use crate::logic::urlencode;

pub async fn crash_groups(
    offset: u64,
    limit: u64,
    q: Option<&str>,
    sort: Option<&str>,
) -> ApiResult<PagedList<CrashGroupRest>> {
    let path = list_path("/rest/v1/crashgroups", offset, limit, q);
    get_json(&with_sort(path, sort)).await
}

pub async fn crash_group(id: i64) -> ApiResult<CrashGroupRest> {
    get_json(&format!("/rest/v1/crashgroups/{id}")).await
}

pub async fn group_crashes(
    id: i64,
    offset: u64,
    limit: u64,
) -> ApiResult<PagedList<CrashReportRest>> {
    let path = format!("/rest/v1/crashgroups/{id}/crashes");
    get_json(&list_path(&path, offset, limit, None)).await
}

pub async fn target_crashes(
    cid: &str,
    offset: u64,
    limit: u64,
) -> ApiResult<PagedList<CrashReportRest>> {
    let path = format!("/rest/v1/targets/{}/crashes", urlencode(cid));
    get_json(&list_path(&path, offset, limit, None)).await
}

/// In the server's own order: as they arrived, the newest first.
pub async fn target_reboots(
    cid: &str,
    offset: u64,
    limit: u64,
) -> ApiResult<PagedList<RebootReportRest>> {
    let path = format!("/rest/v1/targets/{}/reboots", urlencode(cid));
    get_json(&list_path(&path, offset, limit, None)).await
}

/// A target's heartbeats, the last to arrive first. Served whether or not
/// `[diagnostics]` is enabled; a target that never sent one gets an empty page.
pub async fn target_heartbeats(
    cid: &str,
    offset: u64,
    limit: u64,
) -> ApiResult<PagedList<HeartbeatRest>> {
    let path = format!("/rest/v1/targets/{}/heartbeats", urlencode(cid));
    get_json(&list_path(&path, offset, limit, None)).await
}

/// A crash's `attachment`, `stacktrace` or `log`.
fn crash_file_path(cid: &str, crash: i64, what: &str) -> String {
    format!("/rest/v1/targets/{}/crashes/{crash}/{what}", urlencode(cid))
}

/// Where the browser downloads a crash's `attachment`, `stacktrace` or `log`.
pub fn crash_download_url(cid: &str, crash: i64, what: &str) -> String {
    format!("{}{}", base(), crash_file_path(cid, crash, what))
}

/// A crash's `stacktrace` or `log` as text, invalid UTF-8 replaced. Admins only.
pub async fn crash_text(cid: &str, crash: i64, what: &str) -> ApiResult<String> {
    let path = crash_file_path(cid, crash, what);
    let resp = send(reqwest::Method::GET, &path, NO_BODY).await?;
    resp.text().await.map_err(net)
}

pub async fn target_health(cid: &str) -> ApiResult<TargetHealthRest> {
    get_json(&format!("/rest/v1/targets/{}/health", urlencode(cid))).await
}

pub async fn ds_health(id: i64) -> ApiResult<DsHealthRest> {
    get_json(&format!("/rest/v1/distributionsets/{id}/health")).await
}
