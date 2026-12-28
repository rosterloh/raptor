//! Crash reports, crash groups and distribution-set health.

use raptor_api_types::*;

use super::{ApiResult, base, get_json, list_path, with_sort};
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

/// Where the browser downloads a crash's `attachment`, `stacktrace` or `log`.
pub fn crash_download_url(cid: &str, crash: i64, what: &str) -> String {
    let cid = urlencode(cid);
    format!("{}/rest/v1/targets/{cid}/crashes/{crash}/{what}", base())
}

pub async fn ds_health(id: i64) -> ApiResult<DsHealthRest> {
    get_json(&format!("/rest/v1/distributionsets/{id}/health")).await
}
